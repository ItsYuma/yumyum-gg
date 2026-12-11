use gpui::{AnyElement, Context, Entity, div, prelude::*, px};
use yumyum_core::{BuildRowHighlight, Role, order_summoner_spells};

use crate::state::{AppState, ImportRequest};
use crate::theme;
use crate::ui::format::{format_percent, skill_priority};
use crate::ui::main_window::MainWindowView;
use crate::ui::names::{rune_name, rune_style_name, summoner_spell_name};
use crate::ui::text_input::TextInput;
use crate::ui::widgets::{card, muted, pill_button, section_label, t};

pub fn builds_view(view: &MainWindowView, cx: &mut Context<MainWindowView>) -> AnyElement {
    let state_handle = view.state.clone();
    let model = {
        let state = view.state.read(cx);
        BuildModel::capture(state)
    };
    div()
        .flex()
        .flex_col()
        .size_full()
        .gap(px(12.))
        .id("builds-scroll")
        .overflow_y_scroll()
        .child(champ_select_banner(&model))
        .child(selector(
            &model,
            view.champion_input.clone(),
            view.opponent_input.clone(),
            state_handle.clone(),
            cx,
        ))
        .child(style_tabs(&model, state_handle.clone(), cx))
        .child(build_detail(&model, state_handle, cx))
        .into_any_element()
}

struct BuildModel {
    loading: bool,
    error: Option<String>,
    import_status: Option<String>,
    banner: Option<String>,
    choices: Vec<(u32, String)>,
    role: Role,
    queue: String,
    styles: Vec<(usize, String, bool)>,
    detail: Option<BuildDetail>,
    flash_on_f: bool,
    swap_spells: bool,
}

struct BuildDetail {
    title: String,
    win_rate: f32,
    matches: u32,
    patch: String,
    starting: Vec<String>,
    core: Vec<String>,
    fourth: Vec<String>,
    fifth: Vec<String>,
    sixth: Vec<String>,
    skills: String,
    order: String,
    runes: String,
    shards: String,
    spells: String,
    highlight: String,
    next_buy: Option<String>,
    affordable: bool,
}

impl BuildModel {
    fn capture(state: &AppState) -> Self {
        let banner = state.champ_select.as_ref().and_then(|select| {
            if state.gameflow_phase != yumyum_core::GameflowPhase::ChampSelect {
                return None;
            }
            let champion = select
                .local_champion_id
                .map(|id| state.champion_name(id))
                .unwrap_or_else(|| "no champion".into());
            let opponent = select
                .opponent_champion_id
                .map(|id| state.champion_name(id))
                .unwrap_or_else(|| "unknown".into());
            Some(format!(
                "Champ select · {} · {} vs {} · {}",
                champion,
                select.local_role.short_label(),
                opponent,
                select.queue.label()
            ))
        });
        let styles = state
            .available_builds
            .iter()
            .enumerate()
            .map(|(index, build)| {
                (
                    index,
                    format!(
                        "{}  {}  {}",
                        build.style.label(),
                        format_percent(build.win_rate()),
                        build.matches
                    ),
                    index == state.selected_build_idx,
                )
            })
            .collect();
        let detail = state
            .available_builds
            .get(state.selected_build_idx)
            .map(|build| {
                let (spell_d, spell_f) = order_summoner_spells(
                    build.summoner_spells,
                    state.config.flash_on_f,
                    state.config.swap_other_spells,
                );
                let highlight = state
                    .build_progress
                    .as_ref()
                    .map(|progress| match progress.highlight {
                        BuildRowHighlight::Starting => "Starting",
                        BuildRowHighlight::CoreAndFourth => "Core + 4th",
                        BuildRowHighlight::FourthAndFifth => "4th + 5th",
                        BuildRowHighlight::FifthAndSixth => "5th + 6th",
                    })
                    .unwrap_or("Starting");
                let (next_buy, affordable) = match state
                    .build_progress
                    .as_ref()
                    .and_then(|progress| progress.next_buy.clone())
                {
                    Some(advice) if advice.affordable_now => {
                        (Some(format!("BUY NOW  {}", advice.item_name)), true)
                    }
                    Some(advice) => (
                        Some(format!(
                            "{} · {}g left",
                            advice.item_name, advice.gold_needed_from_pocket
                        )),
                        false,
                    ),
                    None => (None, false),
                };
                BuildDetail {
                    title: format!("{} · {}", build.champion_name, build.label),
                    win_rate: build.win_rate(),
                    matches: build.matches,
                    patch: build.patch.clone(),
                    starting: build
                        .starting_items
                        .iter()
                        .map(|id| state.item_label(*id))
                        .collect(),
                    core: build
                        .core_items
                        .iter()
                        .map(|id| state.item_label(*id))
                        .collect(),
                    fourth: option_lines(state, &build.fourth_options),
                    fifth: option_lines(state, &build.fifth_options),
                    sixth: option_lines(state, &build.sixth_options),
                    skills: skill_priority(&build.skill_priority),
                    order: build.skill_order.clone(),
                    runes: format!(
                        "{} / {} · {}",
                        rune_style_name(build.primary_style_id),
                        rune_style_name(build.sub_style_id),
                        build
                            .perk_ids
                            .iter()
                            .map(|id| rune_name(*id))
                            .collect::<Vec<_>>()
                            .join(" · ")
                    ),
                    shards: build
                        .stat_shards
                        .iter()
                        .map(|id| rune_name(*id))
                        .collect::<Vec<_>>()
                        .join(" · "),
                    spells: format!(
                        "D {}   F {}",
                        summoner_spell_name(spell_d),
                        summoner_spell_name(spell_f)
                    ),
                    highlight: highlight.to_string(),
                    next_buy,
                    affordable,
                }
            });
        Self {
            loading: state.build_loading,
            error: state.build_error.clone(),
            import_status: state.import_status.clone(),
            banner,
            choices: state.champion_choices(&state.manual_champion_query),
            role: state.manual_role,
            queue: state.current_queue.label().to_string(),
            styles,
            detail,
            flash_on_f: state.config.flash_on_f,
            swap_spells: state.config.swap_other_spells,
        }
    }
}

fn option_lines(state: &AppState, options: &[yumyum_core::ItemOption]) -> Vec<String> {
    options
        .iter()
        .take(3)
        .map(|option| {
            format!(
                "{}  {}",
                state.item_label(option.item_id),
                format_percent(option.win_rate())
            )
        })
        .collect()
}

fn champ_select_banner(model: &BuildModel) -> AnyElement {
    match &model.banner {
        Some(text) => card()
            .bg(theme::elevated())
            .border_color(theme::gold_accent())
            .child(section_label("CHAMP SELECT"))
            .child(t(text.clone()))
            .into_any_element(),
        None => div()
            .text_xs()
            .text_color(theme::text_muted())
            .child(t(
                "Browse any champion, or lock in during champ select for an automatic build.",
            ))
            .into_any_element(),
    }
}

fn selector(
    model: &BuildModel,
    champion_input: Entity<TextInput>,
    opponent_input: Entity<TextInput>,
    _state: gpui::Entity<AppState>,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let mut roles = Vec::new();
    for role in Role::LANES {
        let active = model.role == role;
        roles.push(pill_button(
            ("build-role", role.ugg_int() as usize),
            role.short_label(),
            active,
            cx.listener(move |this, _, _, cx| {
                this.state
                    .update(cx, |state, cx| state.set_manual_role(role, cx));
            }),
        ));
    }
    let mut champs = Vec::new();
    for (id, name) in &model.choices {
        let id = *id;
        champs.push(pill_button(
            ("build-champ", id as usize),
            name.clone(),
            false,
            cx.listener(move |this, _, _, cx| {
                this.state
                    .update(cx, |state, cx| state.select_champion(id, cx));
            }),
        ));
    }
    card()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(section_label(format!("BUILD LOOKUP · {}", model.queue)))
        .child(
            div()
                .flex()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(muted("Champion"))
                        .child(champion_input),
                )
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(muted("Opponent"))
                        .child(opponent_input),
                )
                .child(
                    div().pt(px(18.)).child(pill_button(
                        "load-build",
                        "Load build",
                        true,
                        cx.listener(|this, _, _, cx| {
                            this.state
                                .update(cx, |state, cx| state.load_manual_build(cx));
                        }),
                    )),
                ),
        )
        .child(div().flex().gap(px(6.)).flex_wrap().children(roles))
        .child(if champs.is_empty() {
            muted("Champion names appear after Data Dragon syncs. You can still type a name and load.")
        } else {
            div().flex().gap(px(6.)).flex_wrap().children(champs).into_any_element()
        })
        .when(model.loading, |this| this.child(muted("Loading builds...")))
        .when(model.error.is_some(), |this| {
            this.child(
                div()
                    .text_sm()
                    .text_color(theme::amber_warn())
                    .child(t(model.error.clone().unwrap_or_default())),
            )
        })
        .into_any_element()
}

fn style_tabs(
    model: &BuildModel,
    _state: gpui::Entity<AppState>,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    if model.styles.is_empty() {
        return div().into_any_element();
    }
    let mut tabs = Vec::new();
    for (index, label, active) in &model.styles {
        let index = *index;
        tabs.push(pill_button(
            ("build-style", index),
            label.clone(),
            *active,
            cx.listener(move |this, _, _, cx| {
                this.state
                    .update(cx, |state, cx| state.select_build(index, cx));
            }),
        ));
    }
    div()
        .flex()
        .gap(px(6.))
        .flex_wrap()
        .children(tabs)
        .into_any_element()
}

fn build_detail(
    model: &BuildModel,
    _state: gpui::Entity<AppState>,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let Some(detail) = &model.detail else {
        return card()
            .child(muted(
                "Pick a champion and role. Recommended, AP, Tank, AD, and the other U.GG styles show up as tabs with win rate and match count.",
            ))
            .into_any_element();
    };
    card()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_lg()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(t(detail.title.clone())),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(theme::winrate_color(detail.win_rate))
                        .child(t(format!(
                            "{}  ·  {} games  ·  {}",
                            format_percent(detail.win_rate),
                            detail.matches,
                            detail.patch
                        ))),
                ),
        )
        .child(section_label(format!("ACTIVE ROW · {}", detail.highlight)))
        .child(line("Starting", &detail.starting))
        .child(line("Core", &detail.core))
        .child(line("4th options", &detail.fourth))
        .child(line("5th options", &detail.fifth))
        .child(line("6th options", &detail.sixth))
        .child(line_text("Skill priority", &detail.skills))
        .child(line_text("Skill order", &detail.order))
        .child(line_text("Runes", &detail.runes))
        .child(line_text("Shards", &detail.shards))
        .child(line_text(
            "Spells",
            &format!(
                "{}  ·  {}{}",
                detail.spells,
                if model.flash_on_f {
                    "Flash on F"
                } else {
                    "Flash on D"
                },
                if model.swap_spells {
                    "  ·  other spells swapped"
                } else {
                    ""
                }
            ),
        ))
        .child(match &detail.next_buy {
            Some(text) if detail.affordable => div()
                .px(px(10.))
                .py(px(4.))
                .rounded(px(999.))
                .bg(theme::green_win())
                .text_color(theme::canvas())
                .text_sm()
                .font_weight(gpui::FontWeight::BOLD)
                .child(t(text.clone()))
                .into_any_element(),
            Some(text) => div()
                .text_sm()
                .child(t(format!("Next Buy  {text}")))
                .into_any_element(),
            None => muted("Next buy appears once a live inventory is available."),
        })
        .child(
            div()
                .flex()
                .gap(px(6.))
                .flex_wrap()
                .child(import_button(
                    "import-runes",
                    "Import Runes",
                    ImportRequest::runes(),
                    cx,
                ))
                .child(import_button(
                    "import-items",
                    "Import Item Set",
                    ImportRequest::items(),
                    cx,
                ))
                .child(import_button(
                    "import-spells",
                    "Import Spells",
                    ImportRequest::spells(),
                    cx,
                ))
                .child(import_button(
                    "import-all",
                    "Import All",
                    ImportRequest::all(),
                    cx,
                )),
        )
        .when(model.import_status.is_some(), |this| {
            this.child(
                div()
                    .text_sm()
                    .text_color(theme::gold_accent())
                    .child(t(model.import_status.clone().unwrap_or_default())),
            )
        })
        .into_any_element()
}

fn import_button(
    id: &'static str,
    label: &'static str,
    request: ImportRequest,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    pill_button(
        id,
        label,
        label == "Import All",
        cx.listener(move |this, _, _, cx| {
            this.state
                .update(cx, |state, cx| state.import_now(request, cx));
        }),
    )
}

fn line(title: &str, items: &[String]) -> AnyElement {
    let joined = if items.is_empty() {
        "—".to_string()
    } else {
        items.join("   ")
    };
    line_text(title, &joined)
}

fn line_text(title: &str, value: &str) -> AnyElement {
    div()
        .flex()
        .gap(px(8.))
        .text_sm()
        .child(
            div()
                .w(px(120.))
                .text_color(theme::text_muted())
                .child(t(title)),
        )
        .child(div().flex_1().child(t(value.to_string())))
        .into_any_element()
}
