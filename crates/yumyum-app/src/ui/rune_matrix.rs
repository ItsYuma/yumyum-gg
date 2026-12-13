//! Shared LoL-client-style Full Rune Tree Matrix (chosen + unchosen slots).
//!
//! Used in both `champion_detail_view.rs` (`Full` mode) and `draft_view.rs`
//! (`Compact` mode) so runes and stat shards always read as a visual grid
//! instead of raw text lists.

use std::path::PathBuf;

use gpui::{AnyElement, FontWeight, ObjectFit, Rgba, div, img, prelude::*, px};
use yumyum_core::{ChampionBuild, EditableRunePage, RuneOption, RuneTree, RuneTreeCatalog, STAT_SHARD_ROWS};

use crate::icons::{IconKey, IconStore};
use crate::theme;
use crate::ui::t;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuneMatrixMode {
    /// Builds / Champion Detail: 38px keystones, 28px minors, 22px stat shards.
    Full,
    /// Draft `Build` tab: 36px keystones, 26px minors, 20px stat shards.
    Compact,
}

#[derive(Clone, Copy)]
struct MatrixMetrics {
    tree_icon: f32,
    keystone: f32,
    minor: f32,
    shard: f32,
    row_gap: f32,
    slot_gap: f32,
    col_gap: f32,
    shard_top_gap: f32,
}

impl RuneMatrixMode {
    const fn metrics(self) -> MatrixMetrics {
        match self {
            Self::Full => MatrixMetrics {
                tree_icon: 20.0,
                keystone: 38.0,
                minor: 28.0,
                shard: 22.0,
                row_gap: 8.0,
                slot_gap: 10.0,
                col_gap: 16.0,
                shard_top_gap: 12.0,
            },
            Self::Compact => MatrixMetrics {
                tree_icon: 18.0,
                keystone: 36.0,
                minor: 26.0,
                shard: 20.0,
                row_gap: 6.0,
                slot_gap: 8.0,
                col_gap: 14.0,
                shard_top_gap: 8.0,
            },
        }
    }
}

/// Renders the complete Primary Tree + Secondary Tree + 3×3 Stat Shards matrix
/// for a [`ChampionBuild`].
pub fn render_build(
    build: &ChampionBuild,
    catalog: &RuneTreeCatalog,
    icons: &IconStore,
    mode: RuneMatrixMode,
) -> AnyElement {
    let page = EditableRunePage::from_build(build, catalog);
    render_page(&page, catalog, icons, mode)
}

/// Renders the complete Primary Tree + Secondary Tree + 3×3 Stat Shards matrix
/// for an [`EditableRunePage`].
pub fn render_page(
    page: &EditableRunePage,
    catalog: &RuneTreeCatalog,
    icons: &IconStore,
    mode: RuneMatrixMode,
) -> AnyElement {
    let m = mode.metrics();
    let primary = catalog.tree(page.primary_style_id);
    let secondary = catalog.tree(page.sub_style_id);

    div()
        .w_full()
        .min_w(px(0.))
        .flex()
        .items_start()
        .gap(px(m.col_gap))
        .child(primary_column(primary, &page.primary_perks, icons, m))
        .child(div().w(px(1.)).self_stretch().bg(theme::border_subtle()))
        .child(secondary_and_shards_column(
            secondary,
            &page.secondary_perks,
            &page.stat_shards,
            icons,
            m,
        ))
        .into_any_element()
}

/// Collects every [`IconKey::Rune`] needed to render a build's full rune matrix
/// (both selected and unselected slots across primary tree, secondary tree, and
/// all 3×3 stat shards).
pub fn matrix_icon_keys(build: &ChampionBuild, catalog: &RuneTreeCatalog) -> Vec<IconKey> {
    let page = EditableRunePage::from_build(build, catalog);
    let mut keys = Vec::with_capacity(32);
    if let Some(primary) = catalog.tree(page.primary_style_id) {
        keys.push(IconKey::Rune(primary.id));
        for opt in &primary.keystones {
            keys.push(IconKey::Rune(opt.id));
        }
        for row in &primary.rows {
            for opt in row {
                keys.push(IconKey::Rune(opt.id));
            }
        }
    }
    if let Some(secondary) = catalog.tree(page.sub_style_id) {
        keys.push(IconKey::Rune(secondary.id));
        for row in &secondary.rows {
            for opt in row {
                keys.push(IconKey::Rune(opt.id));
            }
        }
    }
    for row in STAT_SHARD_ROWS {
        for shard in row {
            keys.push(IconKey::Rune(shard.id));
        }
    }
    keys
}

fn primary_column(
    tree: Option<&RuneTree>,
    selected: &[u32; 4],
    icons: &IconStore,
    m: MatrixMetrics,
) -> AnyElement {
    let Some(tree) = tree else {
        return div().flex_1().into_any_element();
    };
    let mut col = div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(m.row_gap))
        .child(tree_header(tree, icons, m.tree_icon))
        .child(option_row(
            &tree.keystones,
            &[selected[0]],
            m.keystone,
            m.slot_gap,
            theme::gold(),
            icons,
        ));
    for (idx, row) in tree.rows.iter().enumerate() {
        col = col.child(option_row(
            row,
            &[selected[idx + 1]],
            m.minor,
            m.slot_gap,
            theme::gold(),
            icons,
        ));
    }
    col.into_any_element()
}

fn secondary_and_shards_column(
    tree: Option<&RuneTree>,
    selected_secondary: &[u32; 2],
    selected_shards: &[u32; 3],
    icons: &IconStore,
    m: MatrixMetrics,
) -> AnyElement {
    let mut col = div()
        .flex_1()
        .min_w(px(0.))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(m.row_gap));

    if let Some(tree) = tree {
        col = col.child(tree_header(tree, icons, m.tree_icon));
        for row in &tree.rows {
            col = col.child(option_row(
                row,
                selected_secondary,
                m.minor,
                m.slot_gap,
                theme::primary(),
                icons,
            ));
        }
    }

    let mut shard_grid = div()
        .pt(px(m.shard_top_gap))
        .flex()
        .flex_col()
        .items_center()
        .gap(px((m.row_gap - 2.0).max(4.0)));

    for (row_idx, row) in STAT_SHARD_ROWS.iter().enumerate() {
        let chosen = selected_shards[row_idx];
        shard_grid = shard_grid.child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(m.slot_gap))
                .children(row.iter().map(|shard| {
                    let is_selected = shard.id == chosen;
                    let path = icons.path(&IconKey::Rune(shard.id));
                    rune_chip(
                        path,
                        shard.short,
                        m.shard,
                        is_selected,
                        theme::gold(),
                    )
                })),
        );
    }

    col.child(shard_grid).into_any_element()
}

fn tree_header(tree: &RuneTree, icons: &IconStore, icon_size: f32) -> AnyElement {
    let path = icons.path(&IconKey::Rune(tree.id));
    let mut icon_box = div()
        .w(px(icon_size))
        .h(px(icon_size))
        .rounded(px(999.))
        .overflow_hidden()
        .flex_shrink_0()
        .bg(theme::secondary())
        .border_1()
        .border_color(theme::image_outline())
        .flex()
        .items_center()
        .justify_center();
    if let Some(path) = path {
        icon_box = icon_box.child(img(path).size_full().object_fit(ObjectFit::Contain));
    } else {
        icon_box = icon_box
            .text_size(px(9.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme::muted_fg())
            .child(t(initials(&tree.name)));
    }
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .pb(px(2.))
        .child(icon_box)
        .child(
            div()
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::muted_fg())
                .child(t(tree.name.clone())),
        )
        .into_any_element()
}

fn option_row(
    options: &[RuneOption],
    selected: &[u32],
    size: f32,
    gap: f32,
    selected_ring: Rgba,
    icons: &IconStore,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(gap))
        .children(options.iter().map(|opt| {
            let is_selected = selected.contains(&opt.id);
            let path = icons.path(&IconKey::Rune(opt.id));
            rune_chip(path, &opt.short, size, is_selected, selected_ring)
        }))
        .into_any_element()
}

fn rune_chip(
    path: Option<PathBuf>,
    fallback: &str,
    size: f32,
    selected: bool,
    selected_ring: Rgba,
) -> AnyElement {
    let mut chip = div()
        .relative()
        .w(px(size))
        .h(px(size))
        .rounded(px(999.))
        .overflow_hidden()
        .flex_shrink_0()
        .bg(theme::secondary())
        .flex()
        .items_center()
        .justify_center();

    if selected {
        chip = chip
            .opacity(1.0)
            .border(px(1.5))
            .border_color(selected_ring);
    } else {
        chip = chip
            .opacity(0.22)
            .border_1()
            .border_color(theme::border_subtle());
    }

    if let Some(path) = path {
        chip = chip.child(img(path).size_full().object_fit(ObjectFit::Cover));
    } else {
        chip = chip
            .text_size(px((size * 0.32).clamp(8., 11.)))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(if selected {
                theme::foreground()
            } else {
                theme::muted_fg()
            })
            .child(t(initials(fallback)));
    }

    if !selected {
        chip = chip.child(
            div()
                .absolute()
                .inset_0()
                .bg(theme::with_alpha(0x000000, 0.38)),
        );
    }

    chip.into_any_element()
}

fn initials(name: &str) -> String {
    let mut out = String::new();
    for word in name.split_whitespace() {
        if let Some(ch) = word.chars().find(|ch| ch.is_ascii_alphanumeric()) {
            out.push(ch.to_ascii_uppercase());
            if out.len() == 2 {
                break;
            }
        }
    }
    if out.is_empty() { "·".into() } else { out }
}
