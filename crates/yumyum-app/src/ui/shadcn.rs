//! Zero-bloat shadcn/ui GPUI component primitives backed by `crate::theme::palette()`.
//!
//! Tonal surface elevation (no uniform 1px borders on cards), clear button hierarchy,
//! recessed segmented controls, Direction B SVG tier badges, table primitives,
//! empty/error states, and animated loading skeletons.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, ClickEvent, Context, CursorStyle, ElementId, FontWeight,
    Image, ImageFormat, IntoElement, ObjectFit, Rgba, SharedString, Window, div, img, prelude::*,
    pulsating_between, px, rgb,
};
use yumyum_core::{ThemeId, TierGrade};

use crate::theme;
use crate::ui::main_window::MainWindowView;
use crate::ui::{brand_icon, t};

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

pub fn card_header() -> gpui::Div {
    div().p(px(16.)).flex().flex_col().gap(px(4.))
}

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

pub fn button_sm(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    variant: ButtonVariant,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    button_inner(id, label, variant, 26., 10., on_click)
}

// ---------------------------------------------------------------------------
// Badge & Tier Badge
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
        let svg = |bytes: &'static [u8]| Arc::new(Image::from_bytes(ImageFormat::Svg, bytes.to_vec()));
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
        .child(img(tier_icon(grade)).size_full().object_fit(ObjectFit::Contain))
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

pub fn segment(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let p = theme::palette();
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
        .bg(if active {
            rgb(p.accent)
        } else {
            theme::with_alpha(p.background, 0.0)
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

pub fn tabs_list() -> gpui::Div {
    segmented(true)
}

pub fn tabs_trigger(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    segment(id, label, active, on_click)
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

// ---------------------------------------------------------------------------
// 5-Theme Swatch Switcher
// ---------------------------------------------------------------------------

pub fn theme_switcher(
    id_prefix: &'static str,
    active: ThemeId,
    cx: &mut Context<MainWindowView>,
) -> AnyElement {
    let p = theme::palette();
    div()
        .flex()
        .items_center()
        .flex_wrap()
        .gap(px(4.))
        .children(ThemeId::ALL.iter().copied().enumerate().map(|(i, id)| {
            let selected = id == active;
            let swatch = rgb(id.swatch_hex());
            div()
                .id((id_prefix, i))
                .h(px(26.))
                .px(px(9.))
                .rounded(px(6.))
                .border_1()
                .border_color(if selected {
                    theme::with_alpha(id.swatch_hex(), 0.45)
                } else {
                    rgb(p.border)
                })
                .bg(if selected {
                    rgb(p.secondary)
                } else {
                    rgb(p.card)
                })
                .flex()
                .items_center()
                .gap(px(6.))
                .cursor(CursorStyle::PointingHand)
                .text_xs()
                .font_weight(if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if selected {
                    rgb(p.foreground)
                } else {
                    rgb(p.muted_foreground)
                })
                .hover(|style| {
                    if selected {
                        style
                    } else {
                        style.bg(rgb(p.accent))
                    }
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state.update(cx, |state, cx| state.set_theme(id, cx));
                }))
                .child(
                    div()
                        .w(px(8.))
                        .h(px(8.))
                        .flex_shrink_0()
                        .rounded(px(999.))
                        .bg(swatch),
                )
                .child(t(id.label()))
        }))
        .into_any_element()
}
