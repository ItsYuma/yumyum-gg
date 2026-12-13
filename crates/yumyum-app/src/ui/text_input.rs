//! Single-line text field for GPUI 0.3.
//!
//! Printable characters, Backspace, Delete, arrows, Enter, and Ctrl+V are handled
//! on the focused element. Paste reads the platform clipboard synchronously.

use gpui::{
    App, Context, CursorStyle, FocusHandle, KeyDownEvent, MouseButton, Render, SharedString,
    Window, div, prelude::*, px,
};

use crate::theme;
use crate::ui::t;

pub struct TextInput {
    element_id: &'static str,
    focus_handle: FocusHandle,
    placeholder: SharedString,
    content: String,
    cursor: usize,
    masked: bool,
    borderless: bool,
    on_change: Option<Box<dyn Fn(&str, &mut App) + 'static>>,
    on_submit: Option<Box<dyn Fn(&str, &mut Window, &mut App) + 'static>>,
}

impl TextInput {
    pub fn new(
        element_id: &'static str,
        placeholder: impl Into<SharedString>,
        masked: bool,
        initial: impl Into<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let content = initial.into();
        let cursor = content.len();
        Self {
            element_id,
            focus_handle: cx.focus_handle(),
            placeholder: placeholder.into(),
            content,
            cursor,
            masked,
            borderless: false,
            on_change: None,
            on_submit: None,
        }
    }

    pub fn borderless(mut self) -> Self {
        self.borderless = true;
        self
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus_handle.is_focused(window)
    }

    pub fn on_change(mut self, callback: impl Fn(&str, &mut App) + 'static) -> Self {
        self.on_change = Some(Box::new(callback));
        self
    }

    pub fn on_submit(mut self, callback: impl Fn(&str, &mut Window, &mut App) + 'static) -> Self {
        self.on_submit = Some(Box::new(callback));
        self
    }

    pub fn content(&self) -> &str {
        &self.content
    }

    pub fn set_text_silent(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        let text = text.into();
        if text == self.content {
            return;
        }
        self.cursor = text.len();
        self.content = text;
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let key = keystroke.key.to_ascii_lowercase();
        if keystroke.modifiers.control && !keystroke.modifiers.alt && key == "v" {
            self.paste_clipboard(cx);
            return;
        }
        if keystroke.modifiers.control
            || keystroke.modifiers.platform
            || keystroke.modifiers.function
        {
            return;
        }
        match key.as_str() {
            "backspace" => self.backspace(cx),
            "delete" => self.delete_forward(cx),
            "left" => {
                self.move_left();
                cx.notify();
            }
            "right" => {
                self.move_right();
                cx.notify();
            }
            "home" => {
                self.cursor = 0;
                cx.notify();
            }
            "end" => {
                self.cursor = self.content.len();
                cx.notify();
            }
            "enter" => self.submit(window, cx),
            _ => {
                if let Some(text) = keystroke.key_char.as_deref()
                    && !text.is_empty()
                    && text.chars().all(|ch| !ch.is_control())
                {
                    self.insert(text, cx);
                }
            }
        }
    }

    fn paste_clipboard(&mut self, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        let Some(text) = item.text() else {
            return;
        };
        let cleaned: String = text.chars().filter(|ch| !ch.is_control()).collect();
        if !cleaned.is_empty() {
            self.insert(&cleaned, cx);
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.content.clone();
        let callback = self.on_submit.take();
        if let Some(callback) = callback.as_ref() {
            callback(&text, window, cx);
        }
        self.on_submit = callback;
    }

    fn insert(&mut self, extra: &str, cx: &mut Context<Self>) {
        let cursor = self.clamp_cursor();
        self.content.insert_str(cursor, extra);
        self.cursor = cursor + extra.len();
        self.emit_change(cx);
    }

    fn backspace(&mut self, cx: &mut Context<Self>) {
        let cursor = self.clamp_cursor();
        if cursor == 0 {
            return;
        }
        let previous = self.content[..cursor]
            .char_indices()
            .next_back()
            .map(|(index, _)| index)
            .unwrap_or(0);
        self.content.replace_range(previous..cursor, "");
        self.cursor = previous;
        self.emit_change(cx);
    }

    fn delete_forward(&mut self, cx: &mut Context<Self>) {
        let cursor = self.clamp_cursor();
        let Some(next) = self.content[cursor..].chars().next() else {
            return;
        };
        self.content
            .replace_range(cursor..cursor + next.len_utf8(), "");
        self.cursor = cursor;
        self.emit_change(cx);
    }

    fn move_left(&mut self) {
        let cursor = self.clamp_cursor();
        if cursor == 0 {
            return;
        }
        self.cursor = self.content[..cursor]
            .char_indices()
            .next_back()
            .map(|(index, _)| index)
            .unwrap_or(0);
    }

    fn move_right(&mut self) {
        let cursor = self.clamp_cursor();
        if let Some(next) = self.content[cursor..].chars().next() {
            self.cursor = cursor + next.len_utf8();
        }
    }

    fn emit_change(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let text = self.content.clone();
        let callback = self.on_change.take();
        if let Some(callback) = callback.as_ref() {
            callback(&text, cx);
        }
        self.on_change = callback;
    }

    fn clamp_cursor(&self) -> usize {
        self.cursor.min(self.content.len())
    }

    fn display_parts(&self) -> (String, String) {
        let cursor_chars = self.content[..self.clamp_cursor()].chars().count();
        if self.masked {
            let count = self.content.chars().count();
            let left = "•".repeat(cursor_chars);
            let right = "•".repeat(count.saturating_sub(cursor_chars));
            (left, right)
        } else {
            let mut chars = self.content.chars();
            let left: String = chars.by_ref().take(cursor_chars).collect();
            let right: String = chars.collect();
            (left, right)
        }
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus_handle.is_focused(window);
        let placeholder = self.content.is_empty();
        let (left, right) = self.display_parts();
        let id = self.element_id;

        div()
            .id(id)
            .track_focus(&self.focus_handle)
            .w_full()
            .h(px(32.))
            .when(!self.borderless, |el| {
                el.px(px(10.))
                    .bg(if focused {
                        theme::card_bg()
                    } else {
                        theme::muted_bg()
                    })
                    .border_1()
                    .border_color(if focused {
                        theme::ring()
                    } else {
                        theme::border_subtle()
                    })
                    .rounded(px(7.))
            })
            .flex()
            .items_center()
            .gap(px(0.))
            .cursor(CursorStyle::IBeam)
            .text_xs()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.focus(&this.focus_handle, cx);
                }),
            )
            .on_key_down(cx.listener(|this, event, window, cx| {
                this.on_key_down(event, window, cx);
            }))
            .text_color(if placeholder {
                theme::subtle_fg()
            } else {
                theme::text_primary()
            })
            .child(if placeholder && !focused {
                t(self.placeholder.clone())
            } else {
                t(left)
            })
            .when(focused, |this| {
                this.child(
                    div()
                        .w(px(1.5))
                        .h(px(15.))
                        .flex_shrink_0()
                        .bg(theme::primary()),
                )
            })
            .when(!(placeholder && !focused), |this| this.child(t(right)))
    }
}
