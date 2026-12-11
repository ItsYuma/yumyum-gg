use gpui::{
    AnyElement, ClickEvent, CursorStyle, IntoElement, SharedString, Window, div, prelude::*, px,
};

use crate::theme;

pub fn t(text: impl Into<SharedString>) -> SharedString {
    text.into()
}

pub fn section_label(text: impl Into<SharedString>) -> AnyElement {
    div()
        .text_xs()
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .text_color(theme::text_muted())
        .child(text.into())
        .into_any_element()
}

pub fn pill_button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .h(px(28.))
        .px(px(10.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(999.))
        .border_1()
        .cursor(CursorStyle::PointingHand)
        .text_xs()
        .font_weight(gpui::FontWeight::MEDIUM)
        .bg(if active {
            theme::elevated()
        } else {
            theme::surface()
        })
        .border_color(if active {
            theme::gold_accent()
        } else {
            theme::border()
        })
        .text_color(if active {
            theme::gold_accent()
        } else {
            theme::text_primary()
        })
        .hover(|style| style.bg(theme::elevated()))
        .on_click(on_click)
        .child(label.into())
        .into_any_element()
}

pub fn card() -> gpui::Div {
    div()
        .bg(theme::surface())
        .border_1()
        .border_color(theme::border())
        .rounded(px(12.))
        .p(px(14.))
}

pub fn muted(text: impl Into<SharedString>) -> AnyElement {
    div()
        .text_sm()
        .text_color(theme::text_muted())
        .child(text.into())
        .into_any_element()
}

pub fn sentiment_color(sentiment: &yumyum_core::TagSentiment) -> gpui::Rgba {
    match sentiment {
        yumyum_core::TagSentiment::Positive => theme::green_win(),
        yumyum_core::TagSentiment::Warning => theme::amber_warn(),
        yumyum_core::TagSentiment::Neutral => theme::text_muted(),
    }
}
