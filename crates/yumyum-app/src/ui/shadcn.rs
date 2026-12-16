//! Zero-bloat shadcn/ui GPUI component primitives backed by `crate::theme::palette()`.
//!
//! Tonal surface elevation (no uniform 1px borders on cards), clear button hierarchy,
//! recessed segmented controls, Direction B SVG tier badges, table primitives,
//! empty/error states, and animated loading skeletons.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, ClickEvent, CursorStyle, ElementId, FontWeight, Image,
    ImageFormat, IntoElement, ObjectFit, Rgba, SharedString, Window, div, img, prelude::*,
    pulsating_between, px, rgb,
};
use yumyum_core::TierGrade;

use crate::theme::{self, TagTone};
use crate::ui::glyph::{Glyph, glyph};
use crate::ui::{brand_icon, t};

/// Shared scoreboard column widths used by Post-Game and Profile expanded scoreboard.
#[derive(Debug, Clone, Copy)]
pub struct ScoreboardCols {
    pub level: f32,
    pub kda: f32,
    pub cs: f32,
    pub damage: f32,
    pub vision: f32,
    pub gold: f32,
    pub items: f32,
    pub score: f32,
}

pub const SB_COLS: ScoreboardCols = ScoreboardCols {
    level: 52.0,
    kda: 96.0,
    cs: 128.0,
    damage: 120.0,
    vision: 64.0,
    gold: 72.0,
    items: 200.0,
    score: 120.0,
};

// ---------------------------------------------------------------------------
// Surfaces & Cards
// ---------------------------------------------------------------------------

pub fn card() -> gpui::Div {
    div()
        .bg(theme::card_bg())
        .text_color(theme::card_fg())
        .rounded(px(12.))
}

pub fn card_inset() -> gpui::Div {
    div().bg(theme::muted_bg()).rounded(px(8.))
}

pub fn menu_surface() -> gpui::Div {
    div()
        .bg(theme::secondary())
        .border_1()
        .border_color(theme::border())
        .rounded(px(10.))
}

#[allow(dead_code)]
pub fn card_header() -> gpui::Div {
    div().p(px(16.)).flex().flex_col().gap(px(4.))
}

#[allow(dead_code)]
pub fn card_title(text: impl Into<SharedString>) -> AnyElement {
    div()
        .text_base()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::card_fg())
        .child(text.into())
        .into_any_element()
}

pub fn card_description(text: impl Into<SharedString>) -> AnyElement {
    div()
        .text_xs()
        .text_color(theme::muted_fg())
        .child(text.into())
        .into_any_element()
}

pub fn card_content() -> gpui::Div {
    div().px(px(16.)).pb(px(16.)).flex().flex_col().gap(px(10.))
}

// ---------------------------------------------------------------------------
// Button
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum ButtonVariant {
    Primary,
    Secondary,
    Outline,
    Ghost,
    Destructive,
}

fn brighten(hex: u32, amount: f32) -> Rgba {
    let lift = |channel: u32| {
        let channel = channel as f32;
        let mixed = channel + (255.0 - channel) * amount;
        mixed.round().clamp(0.0, 255.0) as u32
    };
    rgb((lift((hex >> 16) & 0xFF) << 16) | (lift((hex >> 8) & 0xFF) << 8) | lift(hex & 0xFF))
}

fn button_inner(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    variant: ButtonVariant,
    height: f32,
    pad_x: f32,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let p = theme::palette();
    let (bg, fg, border_col, hover_bg, hover_border) = match variant {
        ButtonVariant::Primary => {
            let hover = if p.primary_solid == p.primary {
                brighten(p.primary, 0.10)
            } else {
                rgb(p.primary)
            };
            (
                rgb(p.primary_solid),
                rgb(p.primary_foreground),
                rgb(p.primary_solid),
                hover,
                hover,
            )
        }
        ButtonVariant::Secondary => (
            rgb(p.secondary),
            rgb(p.secondary_foreground),
            rgb(p.secondary),
            rgb(p.accent),
            rgb(p.accent),
        ),
        ButtonVariant::Outline => (
            theme::with_alpha(p.background, 0.0),
            rgb(p.foreground),
            theme::border_subtle(),
            theme::with_alpha(p.accent, 0.50),
            rgb(p.border),
        ),
        ButtonVariant::Ghost => (
            theme::with_alpha(p.background, 0.0),
            rgb(p.foreground),
            theme::with_alpha(p.border, 0.0),
            rgb(p.accent),
            theme::with_alpha(p.border, 0.0),
        ),
        ButtonVariant::Destructive => {
            let hover = brighten(p.destructive, 0.10);
            (
                rgb(p.destructive),
                rgb(p.destructive_foreground),
                rgb(p.destructive),
                hover,
                hover,
            )
        }
    };

    div()
        .id(id)
        .h(px(height))
        .px(px(pad_x))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded(px(7.))
        .border_1()
        .border_color(border_col)
        .bg(bg)
        .text_color(fg)
        .text_size(px(12.))
        .whitespace_nowrap()
        .font_weight(FontWeight::MEDIUM)
        .cursor(CursorStyle::PointingHand)
        .hover(move |style| style.bg(hover_bg).border_color(hover_border))
        .on_click(on_click)
        .child(label.into())
        .into_any_element()
}

pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    variant: ButtonVariant,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    button_inner(id, label, variant, 30., 12., on_click)
}

pub fn button_disabled(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    variant: ButtonVariant,
    disabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    if !disabled {
        return button(id, label, variant, on_click);
    }
    let p = theme::palette();
    let (bg, fg, border_col) = match variant {
        ButtonVariant::Primary => (
            rgb(p.primary_solid),
            rgb(p.primary_foreground),
            rgb(p.primary_solid),
        ),
        ButtonVariant::Secondary => (
            rgb(p.secondary),
            rgb(p.secondary_foreground),
            rgb(p.secondary),
        ),
        ButtonVariant::Outline => (
            theme::with_alpha(p.background, 0.0),
            rgb(p.foreground),
            theme::border_subtle(),
        ),
        ButtonVariant::Ghost => (
            theme::with_alpha(p.background, 0.0),
            rgb(p.foreground),
            theme::with_alpha(p.border, 0.0),
        ),
        ButtonVariant::Destructive => (
            rgb(p.destructive),
            rgb(p.destructive_foreground),
            rgb(p.destructive),
        ),
    };
    div()
        .id(id)
        .h(px(30.))
        .px(px(12.))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded(px(7.))
        .border_1()
        .border_color(border_col)
        .bg(bg)
        .text_color(fg)
        .text_size(px(12.))
        .whitespace_nowrap()
        .font_weight(FontWeight::MEDIUM)
        .opacity(0.55)
        .child(label.into())
        .into_any_element()
}

pub fn button_sm(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    variant: ButtonVariant,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    button_inner(id, label, variant, 26., 10., on_click)
}

pub fn button_sm_opts(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    icon: Option<Glyph>,
    variant: ButtonVariant,
    disabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let p = theme::palette();
    let (bg, fg, border_col, hover_bg, hover_border) = match variant {
        ButtonVariant::Primary => {
            let hover = if p.primary_solid == p.primary {
                brighten(p.primary, 0.10)
            } else {
                rgb(p.primary)
            };
            (
                rgb(p.primary_solid),
                rgb(p.primary_foreground),
                rgb(p.primary_solid),
                hover,
                hover,
            )
        }
        ButtonVariant::Secondary => (
            rgb(p.secondary),
            rgb(p.secondary_foreground),
            rgb(p.secondary),
            rgb(p.accent),
            rgb(p.accent),
        ),
        ButtonVariant::Outline => (
            theme::with_alpha(p.background, 0.0),
            rgb(p.foreground),
            theme::border_subtle(),
            theme::with_alpha(p.accent, 0.50),
            rgb(p.border),
        ),
        ButtonVariant::Ghost => (
            theme::with_alpha(p.background, 0.0),
            rgb(p.foreground),
            theme::with_alpha(p.border, 0.0),
            rgb(p.accent),
            theme::with_alpha(p.border, 0.0),
        ),
        ButtonVariant::Destructive => {
            let hover = brighten(p.destructive, 0.10);
            (
                rgb(p.destructive),
                rgb(p.destructive_foreground),
                rgb(p.destructive),
                hover,
                hover,
            )
        }
    };

    let mut el = div()
        .id(id)
        .h(px(26.))
        .px(px(10.))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .rounded(px(7.))
        .border_1()
        .border_color(border_col)
        .bg(bg)
        .text_color(fg)
        .text_size(px(12.))
        .whitespace_nowrap()
        .font_weight(FontWeight::MEDIUM);

    if disabled {
        el = el.opacity(0.55);
    } else {
        el = el
            .cursor(CursorStyle::PointingHand)
            .hover(move |style| style.bg(hover_bg).border_color(hover_border))
            .on_click(on_click);
    }

    el.when_some(icon, |row, g| row.child(glyph(g, 14., fg)))
        .child(label.into())
        .into_any_element()
}

pub fn tag_pill(label: impl Into<SharedString>, tone: TagTone) -> AnyElement {
    let (bg, fg) = theme::tone(tone);
    div()
        .h(px(18.))
        .px(px(7.))
        .rounded(px(5.))
        .bg(bg)
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg)
        .whitespace_nowrap()
        .child(label.into())
        .into_any_element()
}

#[allow(dead_code)]
pub fn tag_pill_mono(label: impl Into<SharedString>, tone: TagTone) -> AnyElement {
    let (bg, fg) = theme::tone(tone);
    div()
        .h(px(18.))
        .px(px(7.))
        .rounded(px(5.))
        .bg(bg)
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .font_family(theme::mono())
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg)
        .whitespace_nowrap()
        .child(label.into())
        .into_any_element()
}

pub fn switch(
    id: impl Into<ElementId>,
    on: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let p = theme::palette();
    let (track_bg, track_hover) = if on {
        (rgb(p.primary_solid), brighten(p.primary_solid, 0.06))
    } else {
        (rgb(p.accent), brighten(p.accent, 0.06))
    };
    let thumb_left = if on { 18.0 } else { 2.0 };

    div()
        .id(id)
        .p(px(6.))
        .m(px(-6.))
        .flex_shrink_0()
        .cursor(CursorStyle::PointingHand)
        .on_click(on_click)
        .child(
            div()
                .relative()
                .w(px(34.))
                .h(px(18.))
                .rounded(px(999.))
                .bg(track_bg)
                .hover(move |style| style.bg(track_hover))
                .child(
                    div()
                        .absolute()
                        .top(px(2.))
                        .left(px(thumb_left))
                        .w(px(14.))
                        .h(px(14.))
                        .rounded(px(999.))
                        .bg(theme::switch_thumb()),
                ),
        )
        .into_any_element()
}

// ---------------------------------------------------------------------------
// Badge & Tier Badge
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum BadgeVariant {
    Default,
    Secondary,
    Outline,
    Positive,
    Warning,
    Destructive,
}

pub fn badge(label: impl Into<SharedString>, variant: BadgeVariant) -> AnyElement {
    let p = theme::palette();
    let (bg, fg, border_col) = match variant {
        BadgeVariant::Default => (
            theme::with_alpha(p.primary, 0.12),
            rgb(p.primary),
            theme::with_alpha(p.primary, 0.22),
        ),
        BadgeVariant::Secondary => (
            rgb(p.secondary),
            rgb(p.secondary_foreground),
            rgb(p.secondary),
        ),
        BadgeVariant::Outline => (
            theme::with_alpha(p.card, 0.0),
            rgb(p.foreground),
            rgb(p.border),
        ),
        BadgeVariant::Positive => (
            theme::with_alpha(p.positive, 0.12),
            rgb(p.positive),
            theme::with_alpha(p.positive, 0.22),
        ),
        BadgeVariant::Warning => (
            theme::with_alpha(p.warning, 0.12),
            rgb(p.warning),
            theme::with_alpha(p.warning, 0.22),
        ),
        BadgeVariant::Destructive => (
            theme::with_alpha(p.destructive, 0.12),
            rgb(p.destructive),
            theme::with_alpha(p.destructive, 0.22),
        ),
    };

    div()
        .px(px(7.))
        .py(px(2.))
        .rounded(px(5.))
        .border_1()
        .border_color(border_col)
        .bg(bg)
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg)
        .child(label.into())
        .into_any_element()
}

fn tier_icon(grade: TierGrade) -> Arc<Image> {
    static ICONS: OnceLock<[Arc<Image>; 6]> = OnceLock::new();
    let icons = ICONS.get_or_init(|| {
        let svg =
            |bytes: &'static [u8]| Arc::new(Image::from_bytes(ImageFormat::Svg, bytes.to_vec()));
        [
            svg(include_bytes!("../../../../assets/tiers/tier-s-plus.svg")),
            svg(include_bytes!("../../../../assets/tiers/tier-s.svg")),
            svg(include_bytes!("../../../../assets/tiers/tier-a.svg")),
            svg(include_bytes!("../../../../assets/tiers/tier-b.svg")),
            svg(include_bytes!("../../../../assets/tiers/tier-c.svg")),
            svg(include_bytes!("../../../../assets/tiers/tier-d.svg")),
        ]
    });
    icons[grade.rank_order() as usize].clone()
}

pub fn tier_badge(grade: TierGrade, size: f32) -> AnyElement {
    div()
        .w(px(size))
        .h(px(size))
        .flex_shrink_0()
        .child(
            img(tier_icon(grade))
                .size_full()
                .object_fit(ObjectFit::Contain),
        )
        .into_any_element()
}

// ---------------------------------------------------------------------------
// Avatar
// ---------------------------------------------------------------------------

pub fn avatar(initials: impl Into<SharedString>, level: u32) -> AnyElement {
    let p = theme::palette();
    div()
        .relative()
        .w(px(48.))
        .h(px(48.))
        .rounded(px(999.))
        .bg(rgb(p.accent))
        .border_1()
        .border_color(theme::image_outline())
        .flex()
        .items_center()
        .justify_center()
        .text_base()
        .font_weight(FontWeight::BOLD)
        .text_color(rgb(p.foreground))
        .child(initials.into())
        .child(
            div()
                .absolute()
                .bottom(px(-4.))
                .right(px(-4.))
                .px(px(4.))
                .py(px(1.))
                .rounded(px(5.))
                .border_1()
                .border_color(rgb(p.border))
                .bg(rgb(p.secondary))
                .text_color(rgb(p.foreground))
                .text_size(px(10.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(t(level.to_string())),
        )
        .into_any_element()
}

// ---------------------------------------------------------------------------
// Segmented Control (replaces TabsList / TabsTrigger)
// ---------------------------------------------------------------------------

pub fn segmented(on_card: bool) -> gpui::Div {
    div()
        .h(px(28.))
        .p(px(2.))
        .rounded(px(8.))
        .bg(if on_card {
            theme::background()
        } else {
            theme::card_bg()
        })
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(2.))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SegmentTone {
    Accent,
    Primary,
}

pub fn segment(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    segment_tone(id, label, active, SegmentTone::Accent, on_click)
}

pub fn segment_tone(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    tone: SegmentTone,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let p = theme::palette();
    let (bg, fg) = if active {
        match tone {
            SegmentTone::Accent => (rgb(p.accent), rgb(p.foreground)),
            SegmentTone::Primary => (rgb(p.primary_solid), rgb(p.primary_foreground)),
        }
    } else {
        (
            theme::with_alpha(p.background, 0.0),
            rgb(p.muted_foreground),
        )
    };
    div()
        .id(id)
        .h(px(24.))
        .px(px(10.))
        .rounded(px(6.))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .text_xs()
        .whitespace_nowrap()
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .bg(bg)
        .text_color(fg)
        .hover(move |style| {
            if active {
                style
            } else {
                style.text_color(rgb(p.foreground))
            }
        })
        .cursor(CursorStyle::PointingHand)
        .on_click(on_click)
        .child(label.into())
        .into_any_element()
}

pub fn segmented_lg() -> gpui::Div {
    div()
        .w_full()
        .h(px(36.))
        .p(px(3.))
        .rounded(px(8.))
        .bg(theme::card_bg())
        .flex()
        .items_center()
        .gap(px(3.))
}

pub fn segment_lg(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    icon: Option<Glyph>,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let p = theme::palette();
    let (bg, fg) = if active {
        (rgb(p.primary_solid), rgb(p.primary_foreground))
    } else {
        (
            theme::with_alpha(p.background, 0.0),
            rgb(p.muted_foreground),
        )
    };
    div()
        .id(id)
        .flex_1()
        .min_w(px(0.))
        .h(px(30.))
        .px(px(12.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .text_size(px(12.))
        .whitespace_nowrap()
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .bg(bg)
        .text_color(fg)
        .hover(move |style| {
            if active {
                style
            } else {
                style.text_color(rgb(p.foreground))
            }
        })
        .cursor(CursorStyle::PointingHand)
        .on_click(on_click)
        .when_some(icon, |row, g| row.child(glyph(g, 14., fg)))
        .child(label.into())
        .into_any_element()
}

pub fn tabs_underline(items: Vec<AnyElement>) -> AnyElement {
    div()
        .h_full()
        .flex()
        .items_stretch()
        .gap(px(2.))
        .children(items)
        .into_any_element()
}

pub fn tab_underline(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let p = theme::palette();
    div()
        .id(id)
        .h_full()
        .px(px(10.))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .border_b_2()
        .border_color(if active {
            rgb(p.primary)
        } else {
            theme::with_alpha(p.background, 0.0)
        })
        .text_size(px(12.))
        .whitespace_nowrap()
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(if active {
            rgb(p.foreground)
        } else {
            rgb(p.muted_foreground)
        })
        .hover(move |style| {
            if active {
                style
            } else {
                style.text_color(rgb(p.foreground))
            }
        })
        .cursor(CursorStyle::PointingHand)
        .on_click(on_click)
        .child(label.into())
        .into_any_element()
}

pub fn setting_row(
    title: impl Into<SharedString>,
    desc: Option<SharedString>,
    control: impl IntoElement,
    last: bool,
) -> AnyElement {
    div()
        .w_full()
        .min_h(px(52.))
        .py(px(10.))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.))
        .when(!last, |row| {
            row.border_b_1().border_color(theme::border_subtle())
        })
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .max_w(px(520.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme::foreground())
                        .child(title.into()),
                )
                .when_some(desc, |col, text| {
                    col.child(
                        div()
                            .text_size(px(12.))
                            .text_color(theme::muted_fg())
                            .child(text),
                    )
                }),
        )
        .child(
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(control),
        )
        .into_any_element()
}

pub fn section(
    title: impl Into<SharedString>,
    desc: impl Into<SharedString>,
    content: impl IntoElement,
) -> AnyElement {
    div()
        .w_full()
        .flex()
        .flex_col()
        .child(
            div()
                .text_size(px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::foreground())
                .child(title.into()),
        )
        .child(
            div()
                .mt(px(2.))
                .text_size(px(12.))
                .text_color(theme::muted_fg())
                .child(desc.into()),
        )
        .child(div().mt(px(12.)).w_full().child(content))
        .into_any_element()
}

// ---------------------------------------------------------------------------
// Progress, Micro Bar, Separator & Alert
// ---------------------------------------------------------------------------

pub fn progress_bar(percent: f32, fill: Rgba) -> AnyElement {
    let clamped = percent.clamp(0.0, 100.0);
    let filled = clamped.max(0.01);
    let empty = (100.0 - clamped).max(0.01);
    div()
        .w_full()
        .h(px(6.))
        .rounded(px(3.))
        .overflow_hidden()
        .bg(theme::secondary())
        .flex()
        .when(clamped > 0.5, |bar| {
            bar.child(div().h_full().flex_grow(filled).bg(fill))
        })
        .child(div().h_full().flex_grow(empty))
        .into_any_element()
}

pub fn micro_bar(frac: f32, fill: Rgba, width: f32) -> AnyElement {
    let clamped = frac.clamp(0.0, 1.0);
    let bar_w = (width * clamped).max(0.0);
    div()
        .w(px(width))
        .h(px(3.))
        .rounded(px(2.))
        .overflow_hidden()
        .bg(theme::with_alpha(theme::palette().accent, 0.60))
        .flex()
        .when(bar_w > 0.5, |track| {
            track.child(div().w(px(bar_w)).h_full().rounded(px(2.)).bg(fill))
        })
        .into_any_element()
}

pub fn separator() -> AnyElement {
    div()
        .w_full()
        .h(px(1.))
        .bg(theme::border_subtle())
        .into_any_element()
}

pub fn alert(
    title: impl Into<SharedString>,
    message: impl Into<SharedString>,
    destructive: bool,
) -> AnyElement {
    let p = theme::palette();
    let title_col = if destructive {
        rgb(p.destructive)
    } else {
        rgb(p.foreground)
    };
    div()
        .p(px(12.))
        .rounded(px(8.))
        .bg(if destructive {
            theme::with_alpha(p.destructive, 0.10)
        } else {
            rgb(p.secondary)
        })
        .when(destructive, |box_el| {
            box_el
                .border_1()
                .border_color(theme::with_alpha(p.destructive, 0.24))
        })
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(title_col)
                .child(title.into()),
        )
        .child(
            div()
                .text_xs()
                .text_color(rgb(p.muted_foreground))
                .child(message.into()),
        )
        .into_any_element()
}

// ---------------------------------------------------------------------------
// Empty, Error & Loading Skeleton States
// ---------------------------------------------------------------------------

pub fn empty_state(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    action: Option<AnyElement>,
) -> AnyElement {
    div()
        .w_full()
        .py(px(40.))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .child(
            div()
                .w(px(32.))
                .h(px(32.))
                .mb(px(4.))
                .opacity(0.55)
                .child(img(brand_icon()).size_full().object_fit(ObjectFit::Contain)),
        )
        .child(
            div()
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::foreground())
                .child(title.into()),
        )
        .child(
            div()
                .max_w(px(320.))
                .text_center()
                .text_size(px(12.))
                .text_color(theme::muted_fg())
                .child(subtitle.into()),
        )
        .when_some(action, |column, el| {
            column.child(div().pt(px(6.)).child(el))
        })
        .into_any_element()
}

pub fn error_state(
    title: impl Into<SharedString>,
    message: impl Into<SharedString>,
    retry: AnyElement,
) -> AnyElement {
    div()
        .w_full()
        .py(px(40.))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .child(
            div()
                .w(px(32.))
                .h(px(32.))
                .mb(px(4.))
                .opacity(0.55)
                .child(img(brand_icon()).size_full().object_fit(ObjectFit::Contain)),
        )
        .child(
            div()
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::destructive())
                .child(title.into()),
        )
        .child(
            div()
                .max_w(px(320.))
                .text_center()
                .text_size(px(12.))
                .text_color(theme::muted_fg())
                .child(message.into()),
        )
        .child(div().pt(px(6.)).child(retry))
        .into_any_element()
}

pub fn skeleton(id: impl Into<ElementId>, w: f32, h: f32, radius: f32) -> AnyElement {
    div()
        .w(px(w))
        .h(px(h))
        .flex_shrink_0()
        .rounded(px(radius))
        .bg(theme::accent())
        .with_animation(
            id,
            Animation::new(Duration::from_millis(1400))
                .repeat()
                .with_easing(pulsating_between(0.35, 0.7)),
            |el, delta| el.opacity(delta),
        )
        .into_any_element()
}

// ---------------------------------------------------------------------------
// Table Primitives
// ---------------------------------------------------------------------------

pub fn table_header() -> gpui::Div {
    div()
        .w_full()
        .h(px(32.))
        .px(px(12.))
        .flex()
        .items_center()
        .gap(px(8.))
        .border_b_1()
        .border_color(theme::border_subtle())
}

pub fn table_row(id: impl Into<ElementId>, last: bool) -> gpui::Stateful<gpui::Div> {
    let hover_bg = theme::with_alpha(theme::palette().accent, 0.55);
    div()
        .id(id)
        .w_full()
        .h(px(44.))
        .px(px(12.))
        .flex()
        .items_center()
        .gap(px(8.))
        .when(!last, |row| {
            row.border_b_1().border_color(theme::border_subtle())
        })
        .cursor(CursorStyle::PointingHand)
        .hover(move |style| style.bg(hover_bg))
}

pub fn td_num(
    text: impl Into<SharedString>,
    color: Rgba,
    width: f32,
    semibold: bool,
) -> AnyElement {
    div()
        .w(px(width))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_end()
        .font_family(theme::mono())
        .text_size(px(13.))
        .font_weight(if semibold {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::NORMAL
        })
        .text_color(color)
        .child(text.into())
        .into_any_element()
}

pub fn keycap(label: impl Into<SharedString>) -> AnyElement {
    div()
        .flex_shrink_0()
        .h(px(18.))
        .px(px(5.))
        .rounded(px(4.))
        .border_1()
        .border_color(theme::border_subtle())
        .bg(theme::secondary())
        .flex()
        .items_center()
        .font_family(theme::mono())
        .text_size(px(10.5))
        .text_color(theme::secondary_fg())
        .child(label.into())
        .into_any_element()
}

fn hanko_colors(tone: TagTone) -> (Rgba, Rgba) {
    if tone == TagTone::Danger {
        let ink = theme::red_chaos();
        return (theme::with_alpha(theme::red_chaos_hex(), 0.12), ink);
    }
    theme::tone(tone)
}

pub fn hanko_stamp(
    kanji: &'static str,
    label: impl Into<SharedString>,
    tone: TagTone,
    _mirrored: bool,
) -> AnyElement {
    let (fill, ink) = hanko_colors(tone);
    let label = label.into();
    div()
        .flex_shrink_0()
        .h(px(20.))
        .pl(px(2.))
        .pr(px(6.))
        .rounded(px(4.))
        .bg(fill)
        .flex()
        .items_center()
        .gap(px(4.))
        .overflow_hidden()
        .child(hanko_seal(kanji, ink, 20.0))
        .child(
            div()
                .text_size(px(11.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(ink)
                .whitespace_nowrap()
                .child(label),
        )
        .into_any_element()
}

#[allow(dead_code)]
pub fn hanko_stamp_sm(kanji: &'static str, tone: TagTone) -> AnyElement {
    let (_, ink) = hanko_colors(tone);
    hanko_seal(kanji, ink, 17.0)
}

fn hanko_seal(kanji: &'static str, ink: Rgba, size: f32) -> AnyElement {
    div()
        .w(px(size))
        .h(px(size))
        .flex_shrink_0()
        .rounded(px(3.))
        .border_1()
        .border_color(ink)
        .flex()
        .items_center()
        .justify_center()
        .font_family(theme::cjk())
        .text_size(px(if size < 18.0 { 10.0 } else { 11.5 }))
        .text_color(ink)
        .child(t(kanji))
        .into_any_element()
}

pub fn hanko_mark(kanji: &'static str) -> AnyElement {
    div()
        .w(px(64.))
        .h(px(64.))
        .rounded(px(8.))
        .border_1()
        .border_dashed()
        .border_color(theme::subtle_fg())
        .flex()
        .items_center()
        .justify_center()
        .font_family(theme::cjk())
        .text_size(px(28.))
        .text_color(theme::muted_fg())
        .child(t(kanji))
        .into_any_element()
}

pub fn mastery_chip(level: u32) -> AnyElement {
    div()
        .flex_shrink_0()
        .h(px(15.))
        .px(px(4.))
        .rounded(px(3.))
        .border_1()
        .border_color(theme::border_subtle())
        .flex()
        .items_center()
        .font_family(theme::mono())
        .text_size(px(10.))
        .whitespace_nowrap()
        .text_color(theme::subtle_fg())
        .child(t(format!("M{level}")))
        .into_any_element()
}

pub fn last_10_ticks(results: &[bool]) -> AnyElement {
    let mut row = div().flex().items_end().gap(px(2.)).h(px(12.));
    for (index, win) in results.iter().take(10).enumerate() {
        let height = if *win { 12.0 } else { 7.0 };
        let color = if *win {
            theme::with_alpha(theme::palette().positive, 0.90)
        } else {
            theme::with_alpha(theme::red_chaos_hex(), 0.75)
        };
        row = row.child(
            div()
                .id(("last10", index))
                .w(px(5.))
                .h(px(height))
                .flex_shrink_0()
                .rounded(px(1.))
                .bg(color),
        );
    }
    row.into_any_element()
}

#[allow(dead_code)]
pub fn alert_warning(
    title: impl Into<SharedString>,
    message: impl Into<SharedString>,
    action: Option<AnyElement>,
) -> AnyElement {
    div()
        .p(px(12.))
        .rounded(px(8.))
        .bg(theme::with_alpha(theme::palette().warning, 0.12))
        .border_1()
        .border_color(theme::with_alpha(theme::palette().warning, 0.28))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .min_w(px(0.))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::amber_warn())
                        .child(title.into()),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme::secondary_fg())
                        .child(message.into()),
                ),
        )
        .when_some(action, |row, action| row.child(action))
        .into_any_element()
}
