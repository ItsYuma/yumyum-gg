//! Compact in-place rune page. Selection stays inside the catalog so Import
//! only sends a page the League client can mark valid.

use gpui::{AnyElement, Context, CursorStyle, FontWeight, SharedString, div, prelude::*, px};
use yumyum_core::{EditableRunePage, RuneOption, RuneTree, RuneTreeCatalog, STAT_SHARD_ROWS};

use crate::state::AppState;
use crate::theme;
use crate::ui::main_window::MainWindowView;
use crate::ui::shadcn::{self, BadgeVariant, ButtonVariant};
use crate::ui::widgets::t;

#[derive(Clone, Copy)]
enum RuneEdit {
    PrimaryTree(u32),
    PrimaryPerk { row: usize, perk: u32 },
    SecondaryTree(u32),
    SecondaryPerk { row: usize, perk: u32 },
    Stat { row: usize, shard: u32 },
    Reset,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PillTone {
    Idle,
    Selected,
    Emphasis,
}

pub fn render(
    scope: &'static str,
    page: &EditableRunePage,
    modified: bool,
    catalog: &RuneTreeCatalog,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let primary = catalog.tree(page.primary_style_id);
    let secondary = catalog.tree(page.sub_style_id);

    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(header(scope, modified, cx))
        .child(
            div()
                .w_full()
                .min_w(px(0.))
                .flex()
                .flex_wrap()
                .gap(px(16.))
                .child(primary_column(scope, page, primary, catalog, cx))
                .child(secondary_column(scope, page, secondary, catalog, cx)),
        )
        .into_any_element()
}

fn header(scope: &'static str, modified: bool, cx: &mut Context<MainWindowView>) -> AnyElement {
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::foreground())
                .child(t("Runes")),
        )
        .when(modified, |row| {
            row.child(shadcn::badge("Edited", BadgeVariant::Secondary))
                .child(shadcn::button(
                    SharedString::from(format!("{scope}-rune-reset")),
                    "Reset",
                    ButtonVariant::Ghost,
                    dispatch(RuneEdit::Reset, cx),
                ))
        })
        .into_any_element()
}

fn primary_column(
    scope: &'static str,
    page: &EditableRunePage,
    primary: Option<&yumyum_core::RuneTree>,
    catalog: &RuneTreeCatalog,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let mut column = column_shell().child(field_label("Primary")).child(path_row(
        scope,
        "primary",
        catalog.trees(),
        None,
        page.primary_style_id,
        true,
        cx,
    ));
    if let Some(tree) = primary {
        column = column.child(perk_row(
            scope,
            "primary",
            0,
            &tree.keystones,
            &[page.primary_perks[0]],
            true,
            cx,
        ));
        for (offset, row) in tree.rows.iter().enumerate() {
            let row_idx = offset + 1;
            column = column.child(perk_row(
                scope,
                "primary",
                row_idx,
                row,
                &[page.primary_perks[row_idx]],
                true,
                cx,
            ));
        }
    }
    column.into_any_element()
}

fn secondary_column(
    scope: &'static str,
    page: &EditableRunePage,
    secondary: Option<&RuneTree>,
    catalog: &RuneTreeCatalog,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let mut column = column_shell()
        .child(field_label("Secondary"))
        .child(path_row(
            scope,
            "secondary",
            catalog.trees(),
            Some(page.primary_style_id),
            page.sub_style_id,
            false,
            cx,
        ));
    if let Some(tree) = secondary {
        for (row_idx, row) in tree.rows.iter().enumerate() {
            column = column.child(perk_row(
                scope,
                "secondary",
                row_idx,
                row,
                &page.secondary_perks,
                false,
                cx,
            ));
        }
    }
    column
        .child(
            div()
                .pt(px(4.))
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(field_label("Stat shards"))
                .children((0..3).map(|row_idx| shard_row(scope, page, row_idx, cx))),
        )
        .into_any_element()
}

fn column_shell() -> gpui::Div {
    div()
        .flex_1()
        .flex_basis(px(280.))
        .min_w(px(220.))
        .flex()
        .flex_col()
        .gap(px(6.))
}

fn field_label(text: &'static str) -> AnyElement {
    div()
        .text_xs()
        .text_color(theme::text_muted())
        .child(t(text))
        .into_any_element()
}

fn path_row(
    scope: &'static str,
    kind: &'static str,
    trees: &[RuneTree],
    skip: Option<u32>,
    selected: u32,
    primary: bool,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_wrap()
        .gap(px(4.))
        .children(
            trees
                .iter()
                .filter(|tree| Some(tree.id) != skip)
                .map(|tree| {
                    let tone = if tree.id == selected {
                        PillTone::Emphasis
                    } else {
                        PillTone::Idle
                    };
                    let edit = if primary {
                        RuneEdit::PrimaryTree(tree.id)
                    } else {
                        RuneEdit::SecondaryTree(tree.id)
                    };
                    choice_pill(
                        SharedString::from(format!("{scope}-{kind}-path-{}", tree.id)),
                        t(tree.name.clone()),
                        tone,
                        dispatch(edit, cx),
                    )
                }),
        )
        .into_any_element()
}

fn perk_row(
    scope: &'static str,
    kind: &'static str,
    row_idx: usize,
    options: &[RuneOption],
    active: &[u32],
    primary: bool,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_wrap()
        .gap(px(4.))
        .children(options.iter().map(|option| {
            let tone = if active.contains(&option.id) {
                PillTone::Selected
            } else {
                PillTone::Idle
            };
            let edit = if primary {
                RuneEdit::PrimaryPerk {
                    row: row_idx,
                    perk: option.id,
                }
            } else {
                RuneEdit::SecondaryPerk {
                    row: row_idx,
                    perk: option.id,
                }
            };
            choice_pill(
                SharedString::from(format!("{scope}-{kind}-{row_idx}-{}", option.id)),
                t(option.short.clone()),
                tone,
                dispatch(edit, cx),
            )
        }))
        .into_any_element()
}

fn shard_row(
    scope: &'static str,
    page: &EditableRunePage,
    row_idx: usize,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let selected = page.stat_shards[row_idx];
    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .flex_wrap()
        .gap(px(4.))
        .children(STAT_SHARD_ROWS[row_idx].iter().map(|shard| {
            let tone = if shard.id == selected {
                PillTone::Selected
            } else {
                PillTone::Idle
            };
            choice_pill(
                SharedString::from(format!("{scope}-shard-{row_idx}-{}", shard.id)),
                t(shard.short),
                tone,
                dispatch(
                    RuneEdit::Stat {
                        row: row_idx,
                        shard: shard.id,
                    },
                    cx,
                ),
            )
        }))
        .into_any_element()
}

fn choice_pill(
    id: impl Into<gpui::ElementId>,
    label: SharedString,
    tone: PillTone,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let p = theme::palette();
    let (bg, border, weight) = match tone {
        PillTone::Emphasis => (
            theme::with_alpha(p.primary, 0.18),
            theme::primary(),
            FontWeight::SEMIBOLD,
        ),
        PillTone::Selected => (
            theme::with_alpha(p.primary, 0.14),
            theme::with_alpha(p.primary, 0.55),
            FontWeight::SEMIBOLD,
        ),
        PillTone::Idle => (theme::secondary(), theme::border(), FontWeight::MEDIUM),
    };
    let hover_bg = match tone {
        PillTone::Idle => theme::accent(),
        PillTone::Selected => theme::with_alpha(p.primary, 0.24),
        PillTone::Emphasis => theme::with_alpha(p.primary, 0.28),
    };
    let hover_border = match tone {
        PillTone::Idle => theme::border(),
        _ => theme::primary(),
    };

    div()
        .id(id)
        .h(px(26.))
        .px(px(8.))
        .max_w(px(148.))
        .min_w(px(0.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .border_1()
        .border_color(border)
        .bg(bg)
        .text_color(theme::foreground())
        .text_xs()
        .font_weight(weight)
        .cursor(CursorStyle::PointingHand)
        .hover(move |style| style.bg(hover_bg).border_color(hover_border))
        .on_click(on_click)
        .child(div().min_w(px(0.)).truncate().child(label))
        .into_any_element()
}

fn dispatch(
    edit: RuneEdit,
    cx: &mut Context<MainWindowView>,
) -> impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static {
    cx.listener(move |this, _: &gpui::ClickEvent, _, cx| {
        this.state
            .update(cx, |state, cx| apply_edit(state, edit, cx));
    })
}

fn apply_edit(state: &mut AppState, edit: RuneEdit, cx: &mut Context<AppState>) {
    match edit {
        RuneEdit::PrimaryTree(id) => state.edit_primary_tree(id, cx),
        RuneEdit::PrimaryPerk { row, perk } => state.edit_primary_perk(row, perk, cx),
        RuneEdit::SecondaryTree(id) => state.edit_secondary_tree(id, cx),
        RuneEdit::SecondaryPerk { row, perk } => state.edit_secondary_perk(row, perk, cx),
        RuneEdit::Stat { row, shard } => state.edit_stat_shard(row, shard, cx),
        RuneEdit::Reset => state.reset_edited_runes(cx),
    }
}
