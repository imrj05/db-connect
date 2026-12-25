//! A single selectable row in a list, such as a connection or a table.

use std::rc::Rc;

use gpui::{div, prelude::*, px, svg, App, ClickEvent, ElementId, SharedString, Window};

use crate::icons::{IconKind, IconTone};
use crate::theme::{Theme, RADIUS_SM};

/// Which surface the row sits on; picks the matching palette.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ListRowTone {
    /// The main canvas: light row on a panel.
    Canvas,
    /// The sidebar: a row on the muted sidebar column.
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
    disclosure: Option<Disclosure>,
}

/// A chevron before the icon that shows or hides the row's children, apart
/// from what clicking the row does.
struct Disclosure {
    expanded: bool,
    on_toggle: OnToggle,
}

type OnToggle = Rc<dyn Fn(&mut Window, &mut App)>;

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
            disclosure: None,
        }
    }

    /// A chevron before the icon: down when `expanded`. Clicking it calls
    /// `on_toggle` and not the row's own click.
    pub fn disclosure(
        mut self,
        expanded: bool,
        on_toggle: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.disclosure = Some(Disclosure {
            expanded,
            on_toggle: Rc::new(on_toggle),
        });
        self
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

        // Selection gets its own tint, so a selected row never looks merely hovered.
        let background = if self.selected {
            theme.selection_muted
        } else {
            background
        };

        let mut content = div().flex_1().min_w(px(0.0)).flex().items_center().gap_2();

        if let Some(disclosure) = self.disclosure {
            let chevron = if disclosure.expanded {
                IconKind::ChevronDown
            } else {
                IconKind::ChevronRight
            };
            let id = ElementId::Name(format!("{}-disclosure", self.id).into());
            let on_toggle = disclosure.on_toggle;
            content = content.child(
                div()
                    .id(id)
                    .size(px(16.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.0))
                    .hover(move |style| style.bg(hover))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        on_toggle(window, cx);
                    })
                    .child(
                        svg()
                            .path(chevron.path(IconTone::Muted))
                            .size(px(12.0))
                            .text_color(detail_color),
                    ),
            );
        }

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

        content = content.child(
            div()
                .flex_1()
                .min_w(px(0.0))
                .truncate()
                .text_size(px(13.0))
                .text_color(label_color)
                .child(self.label),
        );

        // The detail sits on the same line, right-aligned, so every row keeps
        // the same height whether or not it has one.
        if let Some(detail) = self.detail {
            content = content.child(
                div()
                    .flex_shrink_0()
                    .text_size(px(11.0))
                    .text_color(detail_color)
                    .child(detail),
            );
        }

        let mut row = div()
            .id(self.id)
            .w_full()
            // design.md §7: tree rows are 28px.
            .h(px(28.0))
            .px(px(8.0))
            .flex()
            .items_center()
            .rounded(px(RADIUS_SM))
            .bg(background)
            .child(content);

        if let Some(on_click) = self.on_click {
            let hover = if self.selected {
                theme.selection_muted
            } else {
                hover
            };
            row = row
                .hover(move |style| style.bg(hover))
                .on_click(move |event, window, cx| on_click(event, window, cx));
        }

        row
    }
}
