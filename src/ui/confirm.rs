//! The confirmation modal (design.md §9): it says exactly what will happen,
//! names the environment, and confirms with a verb ("Run on billing",
//! "Delete query"), never OK.
//!
//! Nothing is focused but the modal itself when it opens, so an Enter meant
//! for the editor behind it can't confirm. Tab moves between Cancel and the
//! verb, in that order, and stays inside; Enter or Space presses the one
//! focused. Esc cancels.
//!
//! The host draws it over its window with [`overlay`] and acts on
//! [`ConfirmEvent`].

use gpui::{
    actions, div, prelude::*, px, App, Context, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, KeyBinding, ScrollHandle, SharedString, Window,
};

use super::components::{Button, FocusNext, FocusPrevious};
use crate::theme::Theme;

actions!(confirm, [Cancel]);

const CONTEXT: &str = "Confirmation";

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", Cancel, Some(CONTEXT))]);
}

/// What to ask.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    /// "Statement 2 of 3 writes to billing".
    pub title: String,
    /// Why it asks and what confirming does, naming the environment.
    pub message: String,
    /// The exact statements confirming runs, each shown whole.
    pub statements: Vec<String>,
    /// The confirming button's label: a verb.
    pub verb: String,
}

/// The person's answer. Either one closes the modal; the host drops it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmEvent {
    Confirmed,
    Cancelled,
}

pub struct Confirmation {
    request: Request,
    focus: FocusHandle,
    cancel_focus: FocusHandle,
    verb_focus: FocusHandle,
    scroll: ScrollHandle,
}

impl EventEmitter<ConfirmEvent> for Confirmation {}

impl Focusable for Confirmation {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Confirmation {
    pub fn new(request: Request, cx: &mut Context<Self>) -> Self {
        Self {
            request,
            focus: cx.focus_handle(),
            cancel_focus: cx.focus_handle(),
            verb_focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
        }
    }

    fn answer(&mut self, answer: ConfirmEvent, cx: &mut Context<Self>) {
        cx.emit(answer);
    }

    /// Tab and Shift-Tab: Cancel and the verb, round and round.
    fn cycle(&mut self, window: &mut Window) {
        let next = if self.cancel_focus.is_focused(window) {
            &self.verb_focus
        } else {
            &self.cancel_focus
        };
        window.focus(next);
    }
}

/// The modal over its host: the window behind takes no clicks.
pub fn overlay(confirmation: Entity<Confirmation>) -> impl IntoElement {
    div()
        .absolute()
        .inset_0()
        .flex()
        .justify_center()
        .items_start()
        .pt(px(96.0))
        .bg(gpui::rgba(0x0f172a33))
        .occlude()
        .child(confirmation)
}

impl Render for Confirmation {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::default();
        let request = &self.request;

        let statements = (!request.statements.is_empty()).then(|| {
            div()
                .id("confirm-statements")
                .track_scroll(&self.scroll)
                .overflow_y_scroll()
                .max_h(px(220.0))
                .flex()
                .flex_col()
                .gap_2()
                .p_2()
                .rounded(px(4.0))
                .bg(theme.surface_muted)
                .border_1()
                .border_color(theme.border)
                .font_family("Menlo")
                .text_size(px(12.0))
                .text_color(theme.text)
                .children(request.statements.iter().map(|statement| {
                    let statement: SharedString = statement.trim().to_string().into();
                    div().child(statement)
                }))
        });

        div()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(
                cx.listener(|modal, _: &Cancel, _, cx| modal.answer(ConfirmEvent::Cancelled, cx)),
            )
            // Handled here, Tab never reaches the window behind.
            .on_action(cx.listener(|modal, _: &FocusNext, window, _| modal.cycle(window)))
            .on_action(cx.listener(|modal, _: &FocusPrevious, window, _| modal.cycle(window)))
            .w(px(480.0))
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .bg(theme.surface)
            .border_1()
            .border_color(theme.border)
            .rounded(px(10.0))
            .shadow_lg()
            .child(
                div()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child(request.title.clone()),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child(request.message.clone()),
            )
            .children(statements)
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("confirm-cancel", "Cancel")
                            .track_focus(&self.cancel_focus)
                            .on_click(cx.listener(|modal, _, _, cx| {
                                modal.answer(ConfirmEvent::Cancelled, cx)
                            })),
                    )
                    .child(
                        Button::new("confirm-verb", request.verb.clone())
                            .danger()
                            .track_focus(&self.verb_focus)
                            .on_click(cx.listener(|modal, _, _, cx| {
                                modal.answer(ConfirmEvent::Confirmed, cx)
                            })),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> Request {
        Request {
            title: "Delete Monthly totals?".to_string(),
            message: "The saved query is removed.".to_string(),
            statements: Vec::new(),
            verb: "Delete query".to_string(),
        }
    }

    #[gpui::test]
    fn answers_once_per_press(cx: &mut gpui::TestAppContext) {
        let modal = cx.new(|cx| Confirmation::new(request(), cx));
        let answers = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = answers.clone();
        cx.update(|cx| {
            cx.subscribe(&modal, move |_, answer: &ConfirmEvent, _| {
                seen.borrow_mut().push(*answer)
            })
            .detach()
        });
        modal.update(cx, |modal, cx| modal.answer(ConfirmEvent::Confirmed, cx));
        modal.update(cx, |modal, cx| modal.answer(ConfirmEvent::Cancelled, cx));
        assert_eq!(
            *answers.borrow(),
            [ConfirmEvent::Confirmed, ConfirmEvent::Cancelled]
        );
    }
}
