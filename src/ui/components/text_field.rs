//! A single-line text input.
//!
//! Editing is minimal: characters are appended and backspace removes the last
//! one. There is no cursor movement, selection, clipboard, or IME support yet.

use gpui::{
    div, prelude::*, px, rgba, Context, FocusHandle, Keystroke, MouseButton, SharedString, Window,
};

use crate::theme::Theme;

pub struct TextField {
    text: String,
    placeholder: SharedString,
    focus: FocusHandle,
    masked: bool,
}

impl TextField {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            text: String::new(),
            placeholder: placeholder.into(),
            focus: cx.focus_handle(),
            masked: false,
        }
    }

    /// Starts the field with `text` already entered.
    pub fn with_text(mut self, text: impl Into<String>) -> Self {
        self.text = text.into();
        self
    }

    /// Renders the contents as bullets, for secrets such as passwords.
    pub fn masked(mut self) -> Self {
        self.masked = true;
        self
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn set_text(&mut self, text: impl Into<String>, cx: &mut Context<Self>) {
        self.text = text.into();
        cx.notify();
    }
}

/// Applies an edit to `text`, returning whether it changed anything.
fn edit(text: &mut String, keystroke: &Keystroke) -> bool {
    let modifiers = &keystroke.modifiers;
    if modifiers.control || modifiers.alt || modifiers.platform {
        return false;
    }

    if keystroke.key == "backspace" {
        return text.pop().is_some();
    }

    match keystroke.key_char.as_deref() {
        Some(typed) => {
            text.push_str(typed);
            true
        }
        None => false,
    }
}

impl Render for TextField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::default();
        let focused = self.focus.is_focused(window);
        let focus_handle = self.focus.clone();
        let this = cx.weak_entity();

        let mut field = div()
            .track_focus(&self.focus)
            // design.md §6: the `md` control height.
            .h(px(28.0))
            .px(px(10.0))
            .flex()
            .items_center()
            .gap_1()
            .rounded(px(6.0))
            .border_1()
            .border_color(if focused { theme.accent } else { theme.border })
            .bg(theme.surface)
            .text_size(px(13.0))
            .on_mouse_down(MouseButton::Left, move |_, window, _| {
                window.focus(&focus_handle);
            })
            .on_key_down(move |event, _window, cx| {
                let _ = this.update(cx, |field, cx| {
                    if edit(&mut field.text, &event.keystroke) {
                        cx.notify();
                    }
                });
            });

        let caret = || div().w(px(1.0)).h(px(16.0)).bg(theme.accent);

        if self.text.is_empty() {
            if focused {
                field = field.child(caret());
            }
            field = field.child(
                div()
                    .text_color(theme.text_subtle)
                    .child(self.placeholder.clone()),
            );
        } else {
            let shown = if self.masked {
                "•".repeat(self.text.chars().count())
            } else {
                self.text.clone()
            };
            field = field.child(div().text_color(theme.text).child(shown));
            if focused {
                field = field.child(caret());
            }
        }

        // The focus ring sits outside the field, so focusing never shifts the
        // layout: the 2px border is always there and only its colour changes.
        div()
            .rounded(px(8.0))
            .border_2()
            .border_color(if focused {
                theme.focus_ring
            } else {
                rgba(0x00000000)
            })
            .child(field)
    }
}

#[cfg(test)]
mod tests {
    use super::edit;
    use gpui::{Keystroke, Modifiers};

    fn typed(key_char: &str) -> Keystroke {
        Keystroke {
            key: key_char.into(),
            key_char: Some(key_char.into()),
            ..Default::default()
        }
    }

    fn backspace() -> Keystroke {
        Keystroke {
            key: "backspace".into(),
            ..Default::default()
        }
    }

    #[test]
    fn appends_typed_characters() {
        let mut text = String::new();
        assert!(edit(&mut text, &typed("a")));
        assert!(edit(&mut text, &typed("b")));
        assert_eq!(text, "ab");
    }

    #[test]
    fn backspace_removes_the_last_character() {
        let mut text = String::from("ab");
        assert!(edit(&mut text, &backspace()));
        assert_eq!(text, "a");
    }

    #[test]
    fn backspace_on_empty_text_changes_nothing() {
        let mut text = String::new();
        assert!(!edit(&mut text, &backspace()));
        assert!(text.is_empty());
    }

    #[test]
    fn shortcuts_are_ignored() {
        let mut text = String::from("a");
        let mut shortcut = typed("c");
        shortcut.modifiers = Modifiers {
            control: true,
            ..Default::default()
        };
        assert!(!edit(&mut text, &shortcut));
        assert_eq!(text, "a");
    }
}
