//! A single selectable row in a list, such as a connection or a table.

use std::rc::Rc;

use gpui::{div, prelude::*, px, svg, App, ClickEvent, ElementId, SharedString, Window};

use crate::theme::Theme;

/// Which surface the row sits on; picks the matching palette.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ListRowTone {
    /// The main canvas: light row on a panel.
    Canvas,
    /// The sidebar: transparent row on the dark column.
    Sidebar,
}

#[derive(IntoElement)]
pub struct ListRow {
    id: ElementId,
    label: SharedString,
    detail: Option<SharedString>,
    icon: Option<SharedString>,
    selected: bool,
    tone: ListRowTone,
    on_click: Option<Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>>,
}

impl ListRow {
    /// `id` must be unique among the elements of the containing view.
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            detail: None,
            icon: None,
            selected: false,
            tone: ListRowTone::Canvas,
            on_click: None,
        }
    }

    /// A leading icon, given as an asset path.
    pub fn icon(mut self, icon: impl Into<SharedString>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    pub fn detail(mut self, detail: impl Into<SharedString>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn on_sidebar(mut self) -> Self {
        self.tone = ListRowTone::Sidebar;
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

        let (background, hover, label_color, detail_color) = match self.tone {
            ListRowTone::Canvas => (theme.surface, theme.hover, theme.text, theme.text_muted),
            ListRowTone::Sidebar => (
                theme.sidebar,
                theme.sidebar_hover,
                theme.sidebar_text,
                theme.sidebar_text_muted,
            ),
        };

        let background = if self.selected { hover } else { background };

        let mut text = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_sm().text_color(label_color).child(self.label));

        if let Some(detail) = self.detail {
            text = text.child(div().text_sm().text_color(detail_color).child(detail));
        }

        let mut content = div().flex().items_center().gap_2();

        if let Some(icon) = self.icon {
            content = content.child(
                svg()
                    .path(icon)
                    .w(px(16.0))
                    .h(px(16.0))
                    .flex_shrink_0()
                    // GPUI only paints an SVG when the element has a text colour.
                    .text_color(label_color),
            );
        }

        let mut row = div()
            .id(self.id)
            .w_full()
            .px(px(12.0))
            .py(px(6.0))
            .flex()
            .rounded(px(6.0))
            .bg(background)
            .child(content.child(text));

        if let Some(on_click) = self.on_click {
            row = row
                .hover(move |style| style.bg(hover))
                .on_click(move |event, window, cx| on_click(event, window, cx));
        }

        row
    }
}
