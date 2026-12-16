//! Single-line text field for GPUI 0.3.
//!
//! Printable characters, Backspace, Delete, arrows, Enter, and Ctrl+V are handled
//! on the focused element. Paste reads the platform clipboard synchronously.

use gpui::{
    App, Context, CursorStyle, FocusHandle, KeyDownEvent, Modifiers, MouseButton, Render,
    SharedString, Window, div, prelude::*, px,
};

use crate::theme;
use crate::ui::t;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextInputNavKey {
    Up,
    Down,
    Escape,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum KeyAction {
    Paste,
    Backspace,
    Delete,
    MoveLeft,
    MoveRight,
    MoveHome,
    MoveEnd,
    Submit,
    Nav(TextInputNavKey),
    Insert(String),
    Ignore,
}

/// Classifies a keystroke for single-line text input.
///
/// On Windows, `AltGr` (used for `#` via `AltGr+3` on Belgian/European AZERTY
/// layouts, `@`, `€`, `{`, `}`, etc.) sets BOTH `control` and `alt`. Printable
/// characters from `key_char` must be accepted when `control && alt`, while
/// normal `Ctrl+<key>` shortcuts (`control && !alt`) remain guarded.
pub(crate) fn classify_key_action(
    key: &str,
    key_char: Option<&str>,
    modifiers: Modifiers,
) -> KeyAction {
    let key = key.to_ascii_lowercase();
    if modifiers.platform || modifiers.function {
        return KeyAction::Ignore;
    }
    if modifiers.control && !modifiers.alt {
        if key == "v" {
            return KeyAction::Paste;
        }
        return KeyAction::Ignore;
    }
    let is_altgr = modifiers.control && modifiers.alt;
    if !is_altgr {
        match key.as_str() {
            "backspace" => return KeyAction::Backspace,
            "delete" => return KeyAction::Delete,
            "left" => return KeyAction::MoveLeft,
            "right" => return KeyAction::MoveRight,
            "home" => return KeyAction::MoveHome,
            "end" => return KeyAction::MoveEnd,
            "enter" => return KeyAction::Submit,
            "up" => return KeyAction::Nav(TextInputNavKey::Up),
            "down" => return KeyAction::Nav(TextInputNavKey::Down),
            "escape" => return KeyAction::Nav(TextInputNavKey::Escape),
            _ => {}
        }
    }
    if let Some(text) = key_char
        && !text.is_empty()
        && text.chars().all(|ch| !ch.is_control())
    {
        return KeyAction::Insert(text.to_string());
    }
    KeyAction::Ignore
}

type OnChangeCallback = Box<dyn Fn(&str, &mut App) + 'static>;
type OnSubmitCallback = Box<dyn Fn(&str, &mut Window, &mut App) + 'static>;
type OnKeyNavCallback = Box<dyn Fn(TextInputNavKey, &mut Window, &mut App) + 'static>;

pub struct TextInput {
    element_id: &'static str,
    focus_handle: FocusHandle,
    placeholder: SharedString,
    content: String,
    cursor: usize,
    masked: bool,
    borderless: bool,
    on_change: Option<OnChangeCallback>,
    on_submit: Option<OnSubmitCallback>,
    on_key_nav: Option<OnKeyNavCallback>,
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
            on_key_nav: None,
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

    pub fn on_key_nav(
        mut self,
        callback: impl Fn(TextInputNavKey, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_key_nav = Some(Box::new(callback));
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
        match classify_key_action(
            &keystroke.key,
            keystroke.key_char.as_deref(),
            keystroke.modifiers,
        ) {
            KeyAction::Paste => self.paste_clipboard(cx),
            KeyAction::Backspace => self.backspace(cx),
            KeyAction::Delete => self.delete_forward(cx),
            KeyAction::MoveLeft => {
                self.move_left();
                cx.notify();
            }
            KeyAction::MoveRight => {
                self.move_right();
                cx.notify();
            }
            KeyAction::MoveHome => {
                self.cursor = 0;
                cx.notify();
            }
            KeyAction::MoveEnd => {
                self.cursor = self.content.len();
                cx.notify();
            }
            KeyAction::Submit => self.submit(window, cx),
            KeyAction::Nav(nav) => {
                let callback = self.on_key_nav.take();
                if let Some(callback) = callback.as_ref() {
                    callback(nav, window, cx);
                    cx.stop_propagation();
                }
                self.on_key_nav = callback;
            }
            KeyAction::Insert(text) => self.insert(&text, cx),
            KeyAction::Ignore => {}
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

#[cfg(test)]
mod tests {
    use super::*;

    fn mods(control: bool, alt: bool, shift: bool, platform: bool) -> Modifiers {
        Modifiers {
            control,
            alt,
            shift,
            platform,
            function: false,
        }
    }

    #[test]
    fn accepts_windows_altgr_hash_and_other_composed_characters() {
        // Belgian / European AZERTY AltGr+3 -> '#' reports control=true, alt=true on Windows
        assert_eq!(
            classify_key_action("3", Some("#"), mods(true, true, false, false)),
            KeyAction::Insert("#".to_string())
        );
        // AltGr+2 -> '@'
        assert_eq!(
            classify_key_action("2", Some("@"), mods(true, true, false, false)),
            KeyAction::Insert("@".to_string())
        );
        // Plain Shift+3 -> '#' on US QWERTY
        assert_eq!(
            classify_key_action("#", Some("#"), mods(false, false, true, false)),
            KeyAction::Insert("#".to_string())
        );
    }

    #[test]
    fn preserves_ctrl_shortcuts_when_alt_is_not_held() {
        assert_eq!(
            classify_key_action("v", Some("v"), mods(true, false, false, false)),
            KeyAction::Paste
        );
        assert_eq!(
            classify_key_action("c", Some("c"), mods(true, false, false, false)),
            KeyAction::Ignore
        );
        assert_eq!(
            classify_key_action("a", Some("a"), mods(true, false, false, false)),
            KeyAction::Ignore
        );
        assert_eq!(
            classify_key_action("3", Some("#"), mods(false, false, false, true)),
            KeyAction::Ignore
        );
    }

    #[test]
    fn classifies_navigation_and_editing_keys() {
        let none = mods(false, false, false, false);
        assert_eq!(
            classify_key_action("down", None, none),
            KeyAction::Nav(TextInputNavKey::Down)
        );
        assert_eq!(
            classify_key_action("up", None, none),
            KeyAction::Nav(TextInputNavKey::Up)
        );
        assert_eq!(
            classify_key_action("escape", None, none),
            KeyAction::Nav(TextInputNavKey::Escape)
        );
        assert_eq!(classify_key_action("enter", None, none), KeyAction::Submit);
        assert_eq!(
            classify_key_action("backspace", None, none),
            KeyAction::Backspace
        );
    }
}
