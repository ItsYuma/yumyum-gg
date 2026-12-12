//! Zero-bloat shadcn/ui GPUI component primitives backed by `crate::theme::palette()`.
//!
//! Follows shadcn/ui composition conventions: semantic tokens only, `CardHeader` /
//! `CardTitle` / `CardDescription` / `CardContent`, `Button` variants, `Badge` variants,
//! `Avatar` with fallback initials, `TabsList` + `TabsTrigger`, `Progress`, `Separator`,
//! `Alert`, and the 5-theme `theme_switcher`.

use gpui::{
    AnyElement, ClickEvent, Context, CursorStyle, ElementId, IntoElement, Rgba, SharedString,
    Window, div, prelude::*, px, rgb,
};
use yumyum_core::ThemeId;

use crate::theme;
use crate::ui::main_window::MainWindowView;
use crate::ui::widgets::t;

// ---------------------------------------------------------------------------
// Card
// ---------------------------------------------------------------------------

pub fn card() -> gpui::Div {
    div()
        .bg(theme::card_bg())
        .text_color(theme::card_fg())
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
        .font_weight(gpui::FontWeight::SEMIBOLD)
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

pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    variant: ButtonVariant,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let p = theme::palette();
    let (bg, fg, border_col, hover_bg, hover_border) = match variant {
        ButtonVariant::Primary => {
            let hover = brighten(p.primary, 0.10);
            (
                rgb(p.primary),
                rgb(p.primary_foreground),
                rgb(p.primary),
                hover,
                hover,
            )
        }
        ButtonVariant::Secondary => (
            rgb(p.secondary),
            rgb(p.secondary_foreground),
            rgb(p.border),
            rgb(p.accent),
            rgb(p.border),
        ),
        ButtonVariant::Outline => (
            theme::with_alpha(p.background, 0.0),
            rgb(p.foreground),
            rgb(p.border),
            rgb(p.accent),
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
        .h(px(30.))
        .px(px(12.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .border_1()
        .border_color(border_col)
        .bg(bg)
        .text_color(fg)
        .text_xs()
        .font_weight(gpui::FontWeight::MEDIUM)
        .cursor(CursorStyle::PointingHand)
        .hover(move |style| style.bg(hover_bg).border_color(hover_border))
        .on_click(on_click)
        .child(label.into())
        .into_any_element()
}

// ---------------------------------------------------------------------------
// Badge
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
        BadgeVariant::Secondary => (rgb(p.secondary), rgb(p.secondary_foreground), rgb(p.border)),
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
        .font_weight(gpui::FontWeight::MEDIUM)
        .text_color(fg)
        .child(label.into())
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
        .font_weight(gpui::FontWeight::BOLD)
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
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child(t(level.to_string())),
        )
        .into_any_element()
}

// ---------------------------------------------------------------------------
// Tabs
// ---------------------------------------------------------------------------

pub fn tabs_list() -> gpui::Div {
    div()
        .p(px(2.))
        .rounded(px(8.))
        .bg(theme::muted_bg())
        .border_1()
        .border_color(theme::border())
        .flex()
        .items_center()
        .gap(px(2.))
}

pub fn tabs_trigger(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let p = theme::palette();
    div()
        .id(id)
        .h(px(26.))
        .px(px(10.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .text_xs()
        .font_weight(if active {
            gpui::FontWeight::SEMIBOLD
        } else {
            gpui::FontWeight::MEDIUM
        })
        .bg(if active {
            rgb(p.secondary)
        } else {
            theme::with_alpha(p.muted, 0.0)
        })
        .border_1()
        .border_color(if active {
            rgb(p.border)
        } else {
            theme::with_alpha(p.border, 0.0)
        })
        .text_color(if active {
            rgb(p.foreground)
        } else {
            rgb(p.muted_foreground)
        })
        .hover(|style| {
            if active {
                style
            } else {
                style.bg(rgb(p.accent))
            }
        })
        .cursor(CursorStyle::PointingHand)
        .on_click(on_click)
        .child(label.into())
        .into_any_element()
}

// ---------------------------------------------------------------------------
// Progress, Separator & Alert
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
    let (bg, border_col, title_col) = if destructive {
        (
            theme::with_alpha(p.destructive, 0.12),
            theme::with_alpha(p.destructive, 0.28),
            rgb(p.destructive),
        )
    } else {
        (rgb(p.secondary), rgb(p.border), rgb(p.foreground))
    };
    div()
        .p(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(border_col)
        .bg(bg)
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .text_xs()
                .font_weight(gpui::FontWeight::SEMIBOLD)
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
                    gpui::FontWeight::SEMIBOLD
                } else {
                    gpui::FontWeight::MEDIUM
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
