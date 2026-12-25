//! A pop-up list of choices, with the current one ticked.
//!
//! The owner anchors it under or over its trigger, because only the owner knows
//! which corner of which control the list belongs to; this draws the box and
//! the rows, so every pop-up in the app has the same height, hover and tick.

use std::rc::Rc;

use gpui::{
    div, prelude::*, px, svg, App, ClickEvent, ElementId, IntoElement, MouseDownEvent, RenderOnce,
    SharedString, Window,
};

use crate::icons::{IconKind, IconTone};
use crate::theme::{Theme, RADIUS_LG, RADIUS_SM};

/// Every row is this tall, so a list of one choice looks like a list of twenty.
const ROW_HEIGHT: f32 = 24.0;

/// The space the tick takes, kept even when a row is not ticked, so labels line
/// up down the list.
const TICK_WIDTH: f32 = 12.0;

type Listener = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
type Dismiss = Rc<dyn Fn(&MouseDownEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Select {
    id: ElementId,
    min_width: f32,
    width: Option<f32>,
    max_height: Option<f32>,
    on_dismiss: Option<Dismiss>,
    items: Vec<SelectItem>,
}

impl Select {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            min_width: 0.0,
            width: None,
            max_height: None,
            on_dismiss: None,
            items: Vec::new(),
        }
    }

    /// The list is at least this wide, so a long item is never cut off.
    pub fn min_width(mut self, width: f32) -> Self {
        self.min_width = width;
        self
    }

    /// The list matches its trigger's width.
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    /// Scrolls rather than growing past this height.
    pub fn max_height(mut self, height: f32) -> Self {
        self.max_height = Some(height);
        self
    }

    /// Closes when a click lands outside the list.
    pub fn on_dismiss(
        mut self,
        dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_dismiss = Some(Rc::new(dismiss));
        self
    }

    pub fn items(mut self, items: impl IntoIterator<Item = SelectItem>) -> Self {
        self.items = items.into_iter().collect();
        self
    }
}

impl RenderOnce for Select {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let theme = Theme::default();
        let dismiss = self.on_dismiss;
        div()
            .id(self.id)
            .min_w(px(self.min_width))
            .when_some(self.width, |list, width| list.w(px(width)))
            .when_some(self.max_height, |list, height| {
                list.max_h(px(height)).overflow_y_scroll()
            })
            .p(px(4.0))
            .bg(theme.surface)
            .border_1()
            .border_color(theme.border)
            .rounded(px(RADIUS_LG))
            .shadow_lg()
            .occlude()
            .when_some(dismiss, |list, dismiss| {
                list.on_mouse_down_out(move |event, window, cx| dismiss(event, window, cx))
            })
            .children(self.items)
    }
}

#[derive(IntoElement)]
pub struct SelectItem {
    id: ElementId,
    label: SharedString,
    /// Ticks the row: this is what the select is set to now.
    current: bool,
    /// A shortcut shown to the right, such as ⌘↵.
    keys: Option<SharedString>,
    /// The name the element is found by in a test, when it differs from the id.
    debug: Option<SharedString>,
    on_click: Option<Listener>,
}

impl SelectItem {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            current: false,
            keys: None,
            debug: None,
            on_click: None,
        }
    }

    pub fn current(mut self, current: bool) -> Self {
        self.current = current;
        self
    }

    pub fn keys(mut self, keys: impl Into<SharedString>) -> Self {
        self.keys = Some(keys.into());
        self
    }

    pub fn debug(mut self, name: impl Into<SharedString>) -> Self {
        self.debug = Some(name.into());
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

impl RenderOnce for SelectItem {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let theme = Theme::default();
        let current = self.current;
        let keys = self.keys;
        let debug = self.debug;
        let on_click = self.on_click;

        div()
            .id(self.id)
            .when_some(debug, |row, name| {
                row.debug_selector(move || name.to_string())
            })
            .h(px(ROW_HEIGHT))
            .px(px(8.0))
            .flex()
            .items_center()
            .gap_2()
            .rounded(px(RADIUS_SM))
            .text_size(px(12.0))
            .text_color(theme.text)
            .cursor_pointer()
            .hover(move |style| style.bg(theme.selection_muted))
            .when_some(on_click, |row, on_click| {
                row.on_click(move |event, window, cx| on_click(event, window, cx))
            })
            .child(
                div()
                    .w(px(TICK_WIDTH))
                    .flex_shrink_0()
                    .when(current, |slot| {
                        slot.child(
                            svg()
                                .path(IconKind::Check.path(IconTone::Primary))
                                .size(px(TICK_WIDTH))
                                .text_color(theme.text),
                        )
                    }),
            )
            .child(div().flex_1().child(self.label))
            .when_some(keys, |row, keys| {
                row.child(div().text_color(theme.text_muted).child(keys))
            })
    }
}
