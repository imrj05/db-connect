//! A clickable action control.

use std::rc::Rc;

use gpui::{div, prelude::*, px, App, ClickEvent, ElementId, FontWeight, SharedString, Window};

use crate::theme::Theme;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonVariant {
    /// The main action of the surface it sits on.
    Primary,
    /// A supporting action.
    Secondary,
}

#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    variant: ButtonVariant,
    disabled: bool,
    on_click: Option<Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>>,
}

impl Button {
    /// `id` must be unique among the elements of the containing view.
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            variant: ButtonVariant::Secondary,
            disabled: false,
            on_click: None,
        }
    }

    pub fn primary(mut self) -> Self {
        self.variant = ButtonVariant::Primary;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_click(
        mut self,
        listener: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(listener));
        self
    }
}

impl RenderOnce for Button {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let theme = Theme::default();

        let (background, background_hover, text_color, border_color) =
            match (self.variant, self.disabled) {
                (_, true) => (
                    theme.disabled,
                    theme.disabled,
                    theme.disabled_text,
                    theme.border_subtle,
                ),
                (ButtonVariant::Primary, false) => (
                    theme.accent,
                    theme.accent_hover,
                    theme.accent_text,
                    theme.accent,
                ),
                (ButtonVariant::Secondary, false) => {
                    (theme.surface, theme.hover, theme.text, theme.border)
                }
            };

        let mut button = div()
            .id(self.id)
            // design.md §6: the `md` control height.
            .h(px(28.0))
            .px(px(12.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .border_1()
            .border_color(border_color)
            .bg(background)
            .text_color(text_color)
            // design.md §5: control text is 12 / 500.
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .child(self.label);

        if !self.disabled {
            button = button.hover(move |style| style.bg(background_hover));
        }

        if let (false, Some(on_click)) = (self.disabled, self.on_click) {
            button = button.on_click(move |event, window, cx| on_click(event, window, cx));
        }

        button
    }
}
