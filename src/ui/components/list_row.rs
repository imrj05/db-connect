//! A single selectable row in a list, such as a connection or a table.

use std::rc::Rc;

use gpui::{div, prelude::*, px, App, ClickEvent, ElementId, SharedString, Window};

use crate::theme::Theme;

#[derive(IntoElement)]
pub struct ListRow {
    id: ElementId,
    label: SharedString,
    detail: Option<SharedString>,
    selected: bool,
    on_click: Option<Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>>,
}

impl ListRow {
    /// `id` must be unique among the elements of the containing view.
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            detail: None,
            selected: false,
            on_click: None,
        }
    }

    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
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

impl RenderOnce for ListRow {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let theme = Theme::default();

        let mut row = div()
            .id(self.id)
            .w_full()
            .px(px(12.0))
            .py(px(8.0))
            .flex()
            .flex_col()
            .gap_1()
            .rounded(px(6.0))
            .bg(if self.selected {
                theme.hover
            } else {
                theme.surface
            })
            .text_sm()
            .text_color(theme.text)
            .child(self.label);

        if let Some(detail) = self.detail {
            row = row.child(div().text_sm().text_color(theme.text_muted).child(detail));
        }

        if let Some(on_click) = self.on_click {
            row = row
                .hover(move |style| style.bg(theme.hover))
                .on_click(move |event, window, cx| on_click(event, window, cx));
        }

        row
    }
}
