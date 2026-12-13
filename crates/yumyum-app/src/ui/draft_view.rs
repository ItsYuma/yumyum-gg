//! Champ-select draft assistant.
//!
//! Live sessions come from the League client. Outside champ select the same screen
//! runs a local sandbox so the radar, suggestions, and post-lock build can be reviewed
//! without a game.

use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    AnyElement, ClickEvent, Context, CursorStyle, Entity, ObjectFit, Window, div, img, prelude::*,
    px, rgb,
};
use yumyum_core::{
    ChampionBuild, DraftAnalysis, DraftEdge, DraftQuestion, DraftSeatView, DraftSuggestion,
    EditableRunePage, Role, RuneTreeCatalog, draft_edge,
};

use crate::icons::{IconKey, IconStore};
use crate::state::{AppState, ImportRequest};
use crate::theme;
use crate::ui::charts::{draft_radar_chart, win_probability_track};
use crate::ui::format::skill_priority;
use crate::ui::main_window::MainWindowView;
use crate::ui::names::summoner_spell_name;
use crate::ui::rune_editor;
use crate::ui::shadcn::{self, BadgeVariant, ButtonVariant};
use crate::ui::text_input::TextInput;
use crate::ui::widgets::t;

pub fn draft_view(view: &MainWindowView, cx: &mut Context<MainWindowView>) -> AnyElement {
    let model = {
        let state = view.state.read(cx);
        DraftModel::from_state(state)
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
        .child(body(&model, search, cx))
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
            rune_page: state.current_rune_page(),
            rune_catalog: Arc::clone(&state.rune_catalog),
            build_loading: state.build_loading,
            build_error: state.build_error.clone(),
            bench,
            faces,
            icons: state.icons.clone(),
            matrix_label: state.draft_matrix_caption(),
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
    search: Entity<TextInput>,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let Some(analysis) = model.analysis.as_ref() else {
        return empty_state(model, cx);
    };
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .w_full()
        .min_w(px(0.))
        .child(arena(model, analysis, cx))
        .when(model.aram && !model.bench.is_empty(), |column| {
            column.child(bench_strip(model, cx))
        })
        .child(lower_stage(model, analysis, search, cx))
        .into_any_element()
}

fn header(model: &DraftModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    let fraction = model.timer_fraction;
    div()
        .flex()
        .flex_col()
        .min_w(px(0.))
        .w_full()
        .child(control_row(model, cx))
        .when(fraction.is_some(), |column| {
            column.child(timer_bar(fraction.unwrap_or(0.0)))
        })
        .when(
            model.meta_error.is_some() || model.status.is_some(),
            |column| column.child(status_banner(model)),
        )
        .into_any_element()
}

fn control_row(model: &DraftModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .h(px(42.))
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_center()
        .gap(px(8.))
        .child(header_leading(model))
        .child(header_center(model, cx))
        .child(header_trailing(model, cx))
        .into_any_element()
}

fn header_leading(model: &DraftModel) -> AnyElement {
    let seconds = model.timer_seconds;
    div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .items_center()
        .gap(px(8.))
        .overflow_hidden()
        .child(shadcn::badge(phase_copy(model), phase_badge(model)))
        .child(
            div()
                .min_w(px(0.))
                .text_xs()
                .text_color(theme::text_muted())
                .truncate()
                .child(t(model.queue.clone())),
        )
        .when(model.sandbox && !model.live, |row| {
            row.child(shadcn::badge("SANDBOX", BadgeVariant::Warning))
        })
        .when(seconds.is_some(), |row| {
            row.child(
                div()
                    .flex_shrink_0()
                    .text_sm()
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(theme::text_primary())
                    .whitespace_nowrap()
                    .child(t(format!("{}s", seconds.unwrap_or(0)))),
            )
        })
        .when_some(model.matrix_label.clone(), |row, label| {
            row.child(
                div()
                    .flex_shrink_0()
                    .h(px(20.))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(theme::border())
                    .bg(theme::muted_bg())
                    .text_xs()
                    .text_color(theme::text_muted())
                    .whitespace_nowrap()
                    .child(t(label)),
            )
        })
        .into_any_element()
}

fn header_center(model: &DraftModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(role_pills(model, cx))
        .child(mode_pills(model, cx))
        .into_any_element()
}

fn header_trailing(model: &DraftModel, cx: &mut Context<MainWindowView>) -> AnyElement {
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
            ButtonVariant::Secondary,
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
        })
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
        .into_any_element()
}

fn status_banner(model: &DraftModel) -> AnyElement {
    div()
        .pt(px(4.))
        .flex()
        .flex_col()
        .gap(px(2.))
        .min_w(px(0.))
        .when(model.meta_error.is_some(), |column| {
            column.child(
                div()
                    .text_xs()
                    .text_color(theme::destructive())
                    .child(t(format!(
                        "OP.GG meta · {}",
                        model.meta_error.clone().unwrap_or_default()
                    ))),
            )
        })
        .when(model.status.is_some(), |column| {
            column.child(
                div()
                    .text_xs()
                    .text_color(theme::text_muted())
                    .child(t(model.status.clone().unwrap_or_default())),
            )
        })
        .into_any_element()
}

fn timer_bar(fraction: f32) -> AnyElement {
    let fraction = fraction.clamp(0.0, 1.0);
    div()
        .h(px(2.))
        .w_full()
        .flex()
        .bg(theme::secondary())
        .child(
            div()
                .h_full()
                .flex_grow((fraction * 100.0).max(0.01))
                .bg(theme::primary()),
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
        DraftQuestion::Build => "BUILD",
        DraftQuestion::Pick => "PICK",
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

fn empty_state(model: &DraftModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .flex_1()
        .w_full()
        .min_h(px(280.))
        .flex()
        .items_center()
        .justify_center()
        .child(
            shadcn::card()
                .w(px(440.))
                .max_w_full()
                .p(px(20.))
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(shadcn::card_title("No champion select"))
                .child(shadcn::card_description(
                    "Queue on the Rift or in ARAM and the draft lands here. Load a sample to review the radar, bans, and build import.",
                ))
                .when(model.live, |card| {
                    card.child(shadcn::card_description(
                        "Waiting for the League champ-select session.",
                    ))
                })
                .child(shadcn::button(
                    "draft-load-sample",
                    "Load Sample Draft",
                    ButtonVariant::Primary,
                    cx.listener(|this, _, _, cx| {
                        this.state
                            .update(cx, |state, cx| state.load_sample_draft(cx));
                    }),
                )),
        )
        .into_any_element()
}

fn arena(
    model: &DraftModel,
    analysis: &DraftAnalysis,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    shadcn::card()
        .p(px(14.))
        .gap(px(12.))
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .child(ban_probability_row(model, analysis))
        .child(seat_radar_row(model, analysis, cx))
        .into_any_element()
}

fn ban_probability_row(model: &DraftModel, analysis: &DraftAnalysis) -> AnyElement {
    let share = analysis.win_probability.clamp(0.0, 1.0);
    let blue_pct = (share * 100.0).round() as i32;
    let red_pct = 100 - blue_pct;
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .w_full()
        .min_w(px(0.))
        .child(ban_slots(model, &analysis.allies.bans))
        .child(
            div()
                .flex_1()
                .max_w(px(520.))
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
                        .child(percent_label(blue_pct, theme::blue_order()))
                        .child(edge_label(share))
                        .child(percent_label(red_pct, theme::red_chaos())),
                )
                .child(win_probability_track(share))
                .when_some(edge_reason(analysis), |column, reason| {
                    column.child(
                        div()
                            .text_center()
                            .text_size(px(10.))
                            .line_height(px(12.))
                            .text_color(theme::text_muted())
                            .truncate()
                            .child(t(reason.to_string())),
                    )
                }),
        )
        .child(ban_slots(model, &analysis.enemies.bans))
        .into_any_element()
}

fn edge_label(share: f32) -> AnyElement {
    let edge = draft_edge(share);
    let color = match edge {
        DraftEdge::Blue => theme::blue_order(),
        DraftEdge::Red => theme::red_chaos(),
        DraftEdge::Even => theme::text_muted(),
    };
    div()
        .flex_1()
        .min_w(px(0.))
        .text_center()
        .text_size(px(11.))
        .line_height(px(14.))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(color)
        .truncate()
        .child(t(edge.label()))
        .into_any_element()
}

fn edge_reason(analysis: &DraftAnalysis) -> Option<&str> {
    analysis
        .insights
        .iter()
        .find(|line| line.contains("counter") || line.contains("synergy"))
        .or_else(|| analysis.insights.first())
        .map(String::as_str)
}

fn percent_label(percent: i32, color: gpui::Rgba) -> AnyElement {
    div()
        .flex_shrink_0()
        .text_base()
        .font_weight(gpui::FontWeight::BOLD)
        .text_color(color)
        .whitespace_nowrap()
        .child(t(format!("{percent}%")))
        .into_any_element()
}

fn ban_slots(model: &DraftModel, bans: &[u32]) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .flex_shrink_0()
        .children(
            padded_bans(bans)
                .into_iter()
                .map(|id| square_portrait(&model.face(id), 28., 5.)),
        )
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
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .w_full()
        .min_w(px(0.))
        .child(team_seats(model, &analysis.allies.seats, true, cx))
        .child(radar_column(model, analysis))
        .child(team_seats(model, &analysis.enemies.seats, false, cx))
        .into_any_element()
}

fn team_seats(
    model: &DraftModel,
    seats: &[DraftSeatView],
    allies: bool,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .gap(px(6.))
        .items_stretch()
        .children(
            seats
                .iter()
                .enumerate()
                .map(|(index, seat)| seat_column(model, seat, allies, index, cx)),
        )
        .into_any_element()
}

fn seat_column(
    model: &DraftModel,
    seat: &DraftSeatView,
    allies: bool,
    index: usize,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let label = seat_role_label(model, seat);
    div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(5.))
        .child(seat_portrait(model, seat, allies, index, label, cx))
        .child(
            div()
                .text_size(px(10.))
                .line_height(px(12.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(if seat.is_local {
                    theme::text_primary()
                } else {
                    theme::text_muted()
                })
                .child(t(label)),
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
    champion_id: u32,
    champion_name: String,
    portrait: Option<PathBuf>,
}

struct DragSeatPreview {
    champion_id: u32,
    champion_name: String,
    portrait: Option<PathBuf>,
}

impl Render for DragSeatPreview {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let label = if self.champion_name.is_empty() {
            format!("#{}", self.champion_id)
        } else {
            self.champion_name.clone()
        };
        let mut card = div()
            .w(px(72.))
            .h(px(96.))
            .rounded(px(8.))
            .overflow_hidden()
            .relative()
            .border_1()
            .border_color(theme::primary())
            .bg(theme::with_alpha(0x09090B, 0.72))
            .opacity(0.92)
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
                    .text_lg()
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(rgb(0xFAFAFA))
                    .child(t(initial(&label))),
            );
        }
        card.child(
            div()
                .absolute()
                .bottom_0()
                .left_0()
                .right_0()
                .px(px(6.))
                .py(px(4.))
                .bg(theme::with_alpha(0x09090B, 0.78))
                .text_size(px(10.))
                .line_height(px(12.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(0xFAFAFA))
                .truncate()
                .child(t(label)),
        )
    }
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

fn seat_portrait(
    model: &DraftModel,
    seat: &DraftSeatView,
    allies: bool,
    index: usize,
    label: &'static str,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let face = model.face(seat.champion_id);
    let occupied = seat.champion_id != 0;
    let name = if face.name.is_empty() {
        "Open".to_string()
    } else {
        face.name.clone()
    };
    let win_rate = seat_win_rate(seat.meta_win_rate);
    let champion_id = seat.champion_id;
    let role = seat.role;
    let enemy_side = !allies;
    let swap = enemy_side && !model.aram && occupied;
    let mut card = div()
        .id(draft_seat_id(allies, role, index, model.aram))
        .w_full()
        .h(px(188.))
        .rounded(px(6.))
        .overflow_hidden()
        .relative()
        .bg(theme::canvas())
        .border_1()
        .border_color(if seat.is_local {
            theme::primary()
        } else {
            theme::border()
        })
        .flex()
        .items_center()
        .justify_center();
    if occupied {
        card = card
            .child(splash_fill(&face))
            .child(seat_scrim(name.clone(), win_rate))
            .when(seat.hovered, |card| {
                card.child(
                    div()
                        .absolute()
                        .top(px(6.))
                        .left(px(6.))
                        .child(micro_badge("HOVER", rgb(0xFAFAFA))),
                )
            });
    } else {
        card = card.child(
            div()
                .text_size(px(11.))
                .line_height(px(13.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme::text_muted())
                .child(t(label)),
        );
    }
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
        card = card
            .cursor(CursorStyle::OpenHand)
            .hover(|style| style.border_color(theme::ring()))
            .on_drag(
                DraggedSeat {
                    enemy_side,
                    from_role: role,
                    champion_id,
                    champion_name: drag_name,
                    portrait: face.splash().cloned(),
                },
                |dragged, _, _, cx| {
                    cx.new(|_| DragSeatPreview {
                        champion_id: dragged.champion_id,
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
                        .border_color(theme::primary())
                        .bg(theme::with_alpha(theme::palette().primary, 0.14))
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
    if swap {
        card = card.child(
            div()
                .id(gpui::ElementId::named_usize(
                    "draft-seat-swap",
                    usize::from(role.ugg_int()),
                ))
                .occlude()
                .absolute()
                .top(px(6.))
                .right(px(6.))
                .h(px(16.))
                .px(px(4.))
                .rounded(px(4.))
                .flex()
                .items_center()
                .cursor(CursorStyle::PointingHand)
                .bg(theme::with_alpha(0x09090B, 0.72))
                .text_size(px(10.))
                .line_height(px(12.))
                .text_color(rgb(0xFAFAFA))
                .child(t("⇄"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state.update(cx, |state, cx| {
                        state.cycle_enemy_lane(champion_id, role, cx);
                    });
                })),
        );
    }
    card.into_any_element()
}

fn seat_scrim(name: String, win_rate: String) -> AnyElement {
    div()
        .absolute()
        .bottom_0()
        .left_0()
        .right_0()
        .bg(theme::with_alpha(0x09090B, 0.78))
        .px(px(6.))
        .py(px(5.))
        .flex()
        .flex_col()
        .gap(px(1.))
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .text_size(px(11.))
                .line_height(px(13.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(rgb(0xFAFAFA))
                .truncate()
                .child(t(name)),
        )
        .child(
            div()
                .text_size(px(10.))
                .line_height(px(12.))
                .text_color(rgb(0xD4D4D8))
                .truncate()
                .child(t(win_rate)),
        )
        .into_any_element()
}

fn seat_win_rate(rate: Option<f32>) -> String {
    match rate {
        Some(rate) if rate.is_finite() => format!("{:.0}%", rate * 100.0),
        _ => "—".to_string(),
    }
}

fn radar_column(model: &DraftModel, analysis: &DraftAnalysis) -> AnyElement {
    let axes = analysis
        .axes
        .iter()
        .map(|axis| (axis.label, axis.blue_share))
        .collect();
    let mut column = div()
        .min_w(px(220.))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .child(draft_radar_chart(axes, 188.0));
    if let Some(subtitle) = matchup_subtitle(model, analysis) {
        column = column.child(
            div()
                .max_w(px(220.))
                .text_size(px(10.))
                .line_height(px(12.))
                .text_color(theme::text_muted())
                .text_center()
                .truncate()
                .child(t(subtitle)),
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
    search: Entity<TextInput>,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let picking = model.picking();
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .w_full()
        .min_w(px(0.))
        .child(stage_toolbar(model, picking, search, cx))
        .child(if picking {
            suggestion_strip(model, analysis, cx)
        } else {
            build_panel(model, cx)
        })
        .into_any_element()
}

fn stage_toolbar(
    model: &DraftModel,
    picking: bool,
    search: Entity<TextInput>,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let mut row = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .w_full()
        .min_w(px(0.))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .flex()
                .items_center()
                .gap(px(8.))
                .overflow_hidden()
                .child(
                    div()
                        .flex_shrink_0()
                        .text_base()
                        .font_weight(gpui::FontWeight::BOLD)
                        .text_color(theme::text_primary())
                        .whitespace_nowrap()
                        .child(t(question_title(model.question))),
                )
                .when(picking, |row| row.child(filter_chips(model, cx))),
        );
    if picking {
        row = row.child(div().w(px(240.)).flex_shrink_0().child(search));
    }
    row.into_any_element()
}

fn question_title(question: DraftQuestion) -> &'static str {
    match question {
        DraftQuestion::Pick => "Your pick",
        DraftQuestion::Ban => "Your ban",
        DraftQuestion::Build => "Your build",
    }
}

fn filter_chips(model: &DraftModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    let floors = [(0_u8, "All"), (3, "M3+"), (5, "M5+"), (7, "M7+")];
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .min_w(px(0.))
        .overflow_hidden()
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
                            this.state
                                .update(cx, |state, cx| state.set_draft_min_mastery(level, cx));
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
            "My Pool",
            model.pool_only,
            cx.listener(|this, _, _, cx| {
                this.state.update(cx, |state, cx| {
                    let next = !state.draft_pool_only;
                    state.set_draft_pool_only(next, cx);
                });
            }),
        ))
        .into_any_element()
}

fn filter_chip(
    id: impl Into<gpui::ElementId>,
    label: &'static str,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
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
            theme::elevated()
        } else {
            theme::with_alpha(theme::palette().muted, 0.0)
        })
        .border_1()
        .border_color(if active {
            theme::ring()
        } else {
            theme::border()
        })
        .text_color(if active {
            theme::text_primary()
        } else {
            theme::text_muted()
        })
        .cursor(CursorStyle::PointingHand)
        .hover(move |style| {
            if active {
                style
            } else {
                style.bg(theme::elevated())
            }
        })
        .on_click(on_click)
        .child(t(label))
        .into_any_element()
}

fn suggestion_strip(
    model: &DraftModel,
    analysis: &DraftAnalysis,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let shown: Vec<&DraftSuggestion> = analysis.suggestions.iter().take(8).collect();
    if shown.is_empty() {
        return shadcn::card()
            .w_full()
            .px(px(16.))
            .py(px(18.))
            .flex()
            .items_center()
            .child(shadcn::card_description(
                "No matching champions for these filters.",
            ))
            .into_any_element();
    }
    let top_delta = shown
        .first()
        .map(|suggestion| suggestion.win_prob_delta_pp)
        .unwrap_or(0.0);
    div()
        .flex()
        .items_end()
        .gap(px(10.))
        .w_full()
        .min_w(px(0.))
        .pt(px(4.))
        .children(
            shown.into_iter().enumerate().map(|(index, suggestion)| {
                suggestion_column(model, suggestion, index, top_delta, cx)
            }),
        )
        .into_any_element()
}

fn suggestion_column(
    model: &DraftModel,
    suggestion: &DraftSuggestion,
    index: usize,
    top_delta: f32,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let card_h = suggestion_card_height(index, suggestion.win_prob_delta_pp, top_delta);
    let ban = model.question == DraftQuestion::Ban;
    let delta = suggestion.win_prob_delta_pp;
    div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(6.))
        .child(delta_header(index, delta, ban))
        .child(suggestion_card(model, suggestion, index, card_h, ban, cx))
        .into_any_element()
}

fn suggestion_card_height(index: usize, delta: f32, top_delta: f32) -> f32 {
    let rank_t = (index.min(7) as f32) / 7.0;
    let span = 264.0 - 196.0;
    let rank_h = 264.0 - span * rank_t;
    let delta_t = if top_delta.abs() < 0.05 {
        1.0 - rank_t
    } else {
        (delta / top_delta).clamp(0.0, 1.0)
    };
    let delta_h = 196.0 + span * delta_t;
    (rank_h * 0.75 + delta_h * 0.25).clamp(196.0, 268.0)
}

fn delta_header(index: usize, delta: f32, ban: bool) -> AnyElement {
    let hero = index == 0;
    let color = if ban && hero {
        theme::destructive()
    } else if delta > 0.05 {
        theme::green_win()
    } else if delta < -0.05 {
        theme::red_chaos()
    } else {
        theme::text_muted()
    };
    div()
        .w_full()
        .text_center()
        .whitespace_nowrap()
        .text_color(color)
        .font_weight(if hero {
            gpui::FontWeight::BOLD
        } else {
            gpui::FontWeight::SEMIBOLD
        })
        .when(hero, |label| label.text_lg().line_height(px(22.)))
        .when(!hero, |label| label.text_sm().line_height(px(18.)))
        .child(t(format_delta(delta)))
        .into_any_element()
}

fn format_delta(delta: f32) -> String {
    if !delta.is_finite() || delta.abs() < 0.05 {
        "0.0% WP".to_string()
    } else {
        format!("{delta:+.1}% WP")
    }
}

fn suggestion_card(
    model: &DraftModel,
    suggestion: &DraftSuggestion,
    index: usize,
    card_h: f32,
    ban: bool,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let face = model.face(suggestion.champion_id);
    let name = if suggestion.champion_name.is_empty() {
        face.name.clone()
    } else {
        suggestion.champion_name.clone()
    };
    let tier = suggestion.tier_label.clone();
    let champion_id = suggestion.champion_id;
    let border = if index == 0 {
        if ban {
            theme::destructive()
        } else {
            theme::primary()
        }
    } else {
        theme::image_outline()
    };
    div()
        .id(("draft-pick-card", index))
        .w_full()
        .h(px(card_h))
        .rounded(px(7.))
        .overflow_hidden()
        .relative()
        .cursor(CursorStyle::PointingHand)
        .bg(theme::surface())
        .border_1()
        .border_color(border)
        .hover(move |style| style.border_color(if index == 0 { border } else { theme::ring() }))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.state
                .update(cx, |state, cx| state.draft_choose(champion_id, true, cx));
        }))
        .child(splash_fill(&face))
        .when(!tier.is_empty(), |card| {
            card.child(
                div()
                    .absolute()
                    .top(px(6.))
                    .left(px(6.))
                    .child(micro_badge(&tier, tier_color(&tier))),
            )
        })
        .child(pick_scrim(name, suggestion_stats(suggestion)))
        .into_any_element()
}

fn suggestion_stats(suggestion: &DraftSuggestion) -> String {
    let swing = format_delta(suggestion.win_prob_delta_pp);
    let reason = suggestion
        .reasons
        .first()
        .map(|reason| format!(" · {reason}"))
        .unwrap_or_default();
    if !suggestion.has_meta {
        return format!("{swing}{reason}");
    }
    format!(
        "{swing} · {:.0}% WR{reason}",
        suggestion.meta_win_rate * 100.0
    )
}

fn pick_scrim(name: String, stats: String) -> AnyElement {
    div()
        .absolute()
        .bottom_0()
        .left_0()
        .right_0()
        .bg(theme::with_alpha(0x09090B, 0.84))
        .px(px(8.))
        .py(px(7.))
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .text_xs()
                .font_weight(gpui::FontWeight::BOLD)
                .text_color(rgb(0xFAFAFA))
                .truncate()
                .child(t(name)),
        )
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .text_size(px(10.))
                .line_height(px(12.))
                .text_color(rgb(0xA1A1AA))
                .truncate()
                .child(t(stats)),
        )
        .into_any_element()
}

fn splash_fill(face: &Face) -> AnyElement {
    if let Some(path) = face.splash() {
        img(path.clone())
            .absolute()
            .inset_0()
            .size_full()
            .object_fit(ObjectFit::Cover)
            .into_any_element()
    } else {
        div()
            .absolute()
            .inset_0()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(4.))
            .px(px(6.))
            .child(
                div()
                    .text_lg()
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(theme::text_muted())
                    .child(t(initial(&face.name))),
            )
            .child(
                div()
                    .w_full()
                    .min_w(px(0.))
                    .text_xs()
                    .text_center()
                    .text_color(theme::text_muted())
                    .truncate()
                    .child(t(if face.name.is_empty() {
                        "Open".to_string()
                    } else {
                        face.name.clone()
                    })),
            )
            .into_any_element()
    }
}

fn micro_badge(label: &str, color: gpui::Rgba) -> AnyElement {
    div()
        .px(px(5.))
        .py(px(1.))
        .rounded(px(4.))
        .bg(theme::with_alpha(0x09090B, 0.78))
        .text_size(px(10.))
        .line_height(px(12.))
        .font_weight(gpui::FontWeight::BOLD)
        .text_color(color)
        .child(t(label.to_string()))
        .into_any_element()
}

fn tier_color(label: &str) -> gpui::Rgba {
    rgb(match label {
        "OP" => 0xEAB308,
        "S" => 0xC084FC,
        "A" => 0x22D3EE,
        "B" => 0x84CC16,
        "C" => 0xF59451,
        _ => 0xA1A1AA,
    })
}

fn initial(name: &str) -> String {
    name.chars()
        .find(|ch| ch.is_ascii_alphabetic())
        .map(|ch| ch.to_ascii_uppercase().to_string())
        .unwrap_or_else(|| "·".to_string())
}

fn bench_strip(model: &DraftModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .min_w(px(0.))
        .overflow_x_hidden()
        .child(
            div()
                .flex_shrink_0()
                .text_size(px(10.))
                .line_height(px(12.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .text_color(theme::text_muted())
                .child(t("BENCH")),
        )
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
                .child(square_portrait(face, 32., 6.))
        }))
        .into_any_element()
}

fn build_panel(model: &DraftModel, cx: &mut Context<MainWindowView>) -> AnyElement {
    let Some(build) = &model.build else {
        return shadcn::card()
            .p(px(14.))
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
    shadcn::card()
        .p(px(14.))
        .min_w(px(0.))
        .overflow_x_hidden()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(shadcn::card_title(format!(
            "{} · {}",
            build.champion_name,
            build.role.short_label()
        )))
        .child(shadcn::card_description(format!(
            "OP.GG {:.1}% WR over {} games",
            build.win_rate(),
            build.matches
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
        .when_some(model.rune_page.as_ref(), |card, page| {
            card.child(rune_editor::render(
                "draft",
                &page.0,
                page.1,
                &model.rune_catalog,
                cx,
            ))
        })
        .child(line(
            "Spells",
            &format!(
                "{} / {}",
                summoner_spell_name(build.summoner_spells[0]),
                summoner_spell_name(build.summoner_spells[1])
            ),
        ))
        .child(line("Skills", &skill_line(build)))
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
                    .text_color(theme::text_primary())
                    .child(t(model.import_status.clone().unwrap_or_default())),
            )
        })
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
                .flex_shrink_0()
                .text_xs()
                .text_color(theme::text_muted())
                .child(t(title.to_string())),
        )
        .children(ids.iter().copied().filter(|id| *id != 0).map(|id| {
            let path = model.icons.path(&IconKey::Item(id));
            square_portrait(
                &Face {
                    id,
                    name: id.to_string(),
                    path,
                    loading_path: None,
                },
                28.,
                5.,
            )
        }))
        .into_any_element()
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

fn square_portrait(face: &Face, size: f32, radius: f32) -> AnyElement {
    let occupied = face.id != 0;
    let mut tile = div()
        .w(px(size))
        .h(px(size))
        .rounded(px(radius))
        .overflow_hidden()
        .flex_shrink_0()
        .bg(theme::canvas())
        .border_1()
        .border_color(if occupied {
            theme::image_outline()
        } else {
            theme::border()
        })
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
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(theme::text_muted())
                    .child(t(initial(&face.name))),
            );
        }
    }
    tile.into_any_element()
}

#[cfg(test)]
mod tests {
    use super::suggestion_card_height;

    #[test]
    fn suggestion_heights_step_down_with_rank() {
        let top = suggestion_card_height(0, 1.2, 1.2);
        let last = suggestion_card_height(7, 0.0, 1.2);
        assert!((top - 264.0).abs() < 0.01);
        assert!((last - 196.0).abs() < 0.01);
        let mut previous = top;
        for index in 1..=7 {
            let delta = 1.2 * (1.0 - index as f32 / 7.0);
            let height = suggestion_card_height(index, delta, 1.2);
            assert!(
                height <= previous + 0.01,
                "{height} should not exceed {previous}"
            );
            assert!((196.0..=268.0).contains(&height));
            previous = height;
        }
    }
}
