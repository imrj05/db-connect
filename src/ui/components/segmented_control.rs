//! A row of segment buttons with one chosen, for switching a surface between a
//! few modes: the export format, a connection's environment, a setting's value.
//!
//! The track is muted and the chosen segment raised on the surface colour, so
//! the choice reads as a position rather than four separate buttons.

use std::rc::Rc;

use gpui::{
    div, prelude::*, px, App, ClickEvent, ElementId, IntoElement, RenderOnce, Rgba, SharedString,
    Window,
};

use crate::theme::{Theme, RADIUS_MD, RADIUS_SM};

/// Every segment is this tall, so two controls side by side line up.
const HEIGHT: f32 = 24.0;

type Listener = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct SegmentedControl {
    segments: Vec<Segment>,
}

impl SegmentedControl {
    pub fn new() -> Self {
        Self {
            segments: Vec::new(),
        }
    }

    pub fn segments(mut self, segments: impl IntoIterator<Item = Segment>) -> Self {
        self.segments = segments.into_iter().collect();
        self
    }
}

impl RenderOnce for SegmentedControl {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        div()
            .flex()
            .p(px(2.0))
            .gap(px(2.0))
            .rounded(px(RADIUS_MD))
            .bg(Theme::default().surface_muted)
            .border_1()
            .border_color(Theme::default().border_subtle)
            .children(self.segments)
    }
}

#[derive(IntoElement)]
pub struct Segment {
    id: ElementId,
    label: SharedString,
    selected: bool,
    /// A colour dot before the label, such as a connection's environment.
    dot: Option<Rgba>,
    on_click: Option<Listener>,
}

impl Segment {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            selected: false,
            dot: None,
            on_click: None,
        }
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn dot(mut self, color: Rgba) -> Self {
        self.dot = Some(color);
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

impl RenderOnce for Segment {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let theme = Theme::default();
        let selected = self.selected;
        let dot = self.dot;
        let on_click = self.on_click;

        div()
            .id(self.id)
            .flex_1()
            .h(px(HEIGHT))
            .flex()
            .items_center()
            .justify_center()
            .gap_1()
            .rounded(px(RADIUS_SM))
            .border_2()
            .border_color(gpui::rgba(0x00000000))
            .text_size(px(12.0))
            .cursor_pointer()
            .tab_index(0)
            .focus(move |style| style.border_color(theme.focus_ring))
            .when(selected, |segment| {
                segment
                    .bg(theme.raised)
                    .border_color(theme.border)
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme.text)
            })
            .when(!selected, |segment| {
                segment
                    .text_color(theme.text_muted)
                    .hover(move |style| style.text_color(theme.text))
            })
            .when_some(on_click, |segment, on_click| {
                segment.on_click(move |event, window, cx| on_click(event, window, cx))
            })
            .when_some(dot, |segment, color| {
                segment.child(div().size(px(6.0)).rounded_full().bg(color))
            })
            .child(self.label)
    }
}
