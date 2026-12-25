//! The confirmation modal (design.md §9): it says exactly what will happen,
//! names the environment, and confirms with a verb ("Run on billing",
//! "Delete query"), never OK.
//!
//! Nothing is focused but the modal itself when it opens, so an Enter meant
//! for the editor behind it can't confirm. Tab moves between its buttons
//! (Copy, Cancel, the verb), in that order, and stays inside; Enter or Space
//! presses the one focused. Esc cancels.
//!
//! Statements are drawn as highlighted SQL. A request can offer Copy, which
//! puts them all on the clipboard, and can hold the verb back with a reason
//! (a locked production window), leaving the SQL to read.
//!
//! The host draws it over its window with [`overlay`] and acts on
//! [`ConfirmEvent`].

use gpui::{
    actions, div, prelude::*, px, App, ClipboardItem, Context, Entity, EventEmitter, FocusHandle,
    Focusable, FontWeight, KeyBinding, ScrollHandle, SharedString, StyledText, Window,
};

use super::components::{sql_highlights, Button, FocusNext, FocusPrevious};
use crate::theme::{Theme, RADIUS_XL};

actions!(confirm, [Cancel]);

const CONTEXT: &str = "Confirmation";

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("escape", Cancel, Some(CONTEXT))]);
}

/// What to ask.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Request {
    /// "Statement 2 of 3 writes to billing".
    pub title: String,
    /// Why it asks and what confirming does, naming the environment.
    pub message: String,
    /// The exact statements confirming runs, each shown whole.
    pub statements: Vec<String>,
    /// The confirming button's label: a verb.
    pub verb: String,
    /// Offer Copy, for the statements.
    pub copy: bool,
    /// Why the verb can't be pressed now, shown beside it; `None` when it can.
    pub blocked: Option<String>,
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
    copy_focus: FocusHandle,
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
            copy_focus: cx.focus_handle(),
            cancel_focus: cx.focus_handle(),
            verb_focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
        }
    }

    fn answer(&mut self, answer: ConfirmEvent, cx: &mut Context<Self>) {
        cx.emit(answer);
    }

    /// The buttons Tab visits, in order: the ones this request shows enabled.
    fn stops(&self) -> Vec<&FocusHandle> {
        let mut stops = Vec::new();
        if self.request.copy {
            stops.push(&self.copy_focus);
        }
        stops.push(&self.cancel_focus);
        if self.request.blocked.is_none() {
            stops.push(&self.verb_focus);
        }
        stops
    }

    /// Tab and Shift-Tab: round and round the buttons.
    fn cycle(&mut self, forward: bool, window: &mut Window) {
        let stops = self.stops();
        let next = match stops.iter().position(|focus| focus.is_focused(window)) {
            Some(at) if forward => (at + 1) % stops.len(),
            Some(at) => (at + stops.len() - 1) % stops.len(),
            None if forward => 0,
            None => stops.len() - 1,
        };
        window.focus(stops[next]);
    }

    /// Every statement, one per line, for the clipboard.
    fn copy_text(&self) -> String {
        self.request
            .statements
            .iter()
            .map(|statement| statement.trim())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// The modal over its host: the window behind takes no clicks.
pub fn overlay(confirmation: Entity<Confirmation>) -> impl IntoElement {
    let theme = Theme::default();
    div()
        .absolute()
        .inset_0()
        .flex()
        .justify_center()
        .items_start()
        .pt(px(96.0))
        .bg(theme.overlay_scrim)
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
                .rounded(px(6.0))
                .bg(theme.surface_muted)
                .border_1()
                .border_color(theme.border)
                .font_family("Menlo")
                .text_size(px(12.0))
                .text_color(theme.text)
                .children(request.statements.iter().map(|statement| {
                    let statement: SharedString = statement.trim().to_string().into();
                    let highlights = sql_highlights(&statement);
                    div().child(StyledText::new(statement).with_highlights(highlights))
                }))
        });

        div()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(
                cx.listener(|modal, _: &Cancel, _, cx| modal.answer(ConfirmEvent::Cancelled, cx)),
            )
            // Handled here, Tab never reaches the window behind.
            .on_action(cx.listener(|modal, _: &FocusNext, window, _| modal.cycle(true, window)))
            .on_action(
                cx.listener(|modal, _: &FocusPrevious, window, _| modal.cycle(false, window)),
            )
            .w(px(480.0))
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .bg(theme.surface)
            .border_1()
            .border_color(theme.border)
            .rounded(px(RADIUS_XL))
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
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .when(request.copy, |buttons| {
                        let text = self.copy_text();
                        buttons.child(
                            Button::new("confirm-copy", "Copy")
                                .track_focus(&self.copy_focus)
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
                                }),
                        )
                    })
                    // Copy sits apart, on the left; the answers on the right.
                    .child(div().flex_1())
                    .when_some(request.blocked.clone(), |buttons, reason| {
                        buttons.child(
                            div()
                                .text_size(px(12.0))
                                .text_color(theme.text_muted)
                                .child(reason),
                        )
                    })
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
                            .disabled(request.blocked.is_some())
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
            ..Default::default()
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

    #[gpui::test]
    fn tab_visits_copy_cancel_and_an_enabled_verb(cx: &mut gpui::TestAppContext) {
        let ask = |copy, blocked: Option<&str>| Request {
            statements: vec!["update t set a = 1;".into(), " update t set b = 2; ".into()],
            copy,
            blocked: blocked.map(str::to_string),
            ..request()
        };
        let (modal, cx) = cx.add_window_view(|_, cx| Confirmation::new(ask(true, None), cx));
        let order = |cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                modal.update(cx, |modal, _| {
                    modal.cycle(true, window);
                    let modal = &*modal;
                    if modal.copy_focus.is_focused(window) {
                        "copy"
                    } else if modal.cancel_focus.is_focused(window) {
                        "cancel"
                    } else {
                        "verb"
                    }
                })
            })
        };
        let seen: Vec<_> = (0..4).map(|_| order(cx)).collect();
        assert_eq!(seen, ["copy", "cancel", "verb", "copy"]);
        cx.update(|_, cx| {
            assert_eq!(
                modal.read(cx).copy_text(),
                "update t set a = 1;\nupdate t set b = 2;"
            )
        });

        // Held back: Tab skips the verb.
        cx.update(|_, cx| modal.update(cx, |modal, _| modal.request = ask(true, Some("Locked"))));
        let seen: Vec<_> = (0..3).map(|_| order(cx)).collect();
        assert_eq!(seen, ["cancel", "copy", "cancel"]);
    }
}
