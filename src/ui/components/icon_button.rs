//! A square button that shows only an icon, such as a panel toggle.
//!
//! It behaves like [`super::Button`]: a tab stop when enabled, clicked by Enter or
//! Space, and not focused by a mouse click. Because there is no visible label, the
//! name it is given shows as a tooltip on hover (design.md §7: icon-only controls
//! carry a name).

use std::rc::Rc;

use gpui::{
    div, prelude::*, px, rgba, svg, AnyView, App, ClickEvent, Context, ElementId, MouseButton,
    SharedString, Window,
};

use crate::icons::{IconKind, IconTone};
use crate::theme::{Theme, RADIUS_MD};

#[derive(IntoElement)]
pub struct IconButton {
    id: ElementId,
    icon: IconKind,
    label: SharedString,
    shortcut: Option<SharedString>,
    active: bool,
    disabled: bool,
    on_click: Option<Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>>,
}

impl IconButton {
    /// `label` names the action ("Hide sidebar") and appears as the tooltip.
    pub fn new(id: impl Into<ElementId>, icon: IconKind, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            icon,
            label: label.into(),
            shortcut: None,
            active: false,
            disabled: false,
            on_click: None,
        }
    }

    /// The key that does the same thing, shown in the tooltip.
    pub fn shortcut(mut self, shortcut: impl Into<SharedString>) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }

    /// Draws the button pressed in, for a toggle whose panel is showing.
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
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

impl RenderOnce for IconButton {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let theme = Theme::default();
        let enabled = !self.disabled && self.on_click.is_some();

        let tone = match (enabled, self.active) {
            (false, _) => IconTone::Subtle,
            (true, true) => IconTone::Primary,
            (true, false) => IconTone::Muted,
        };

        let mut face = div()
            .size(px(24.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .child(
                svg()
                    .path(self.icon.path(tone))
                    .size(px(16.0))
                    // GPUI only paints an SVG when the element has a text colour.
                    .text_color(theme.text),
            );

        if self.active {
            face = face.bg(theme.hover);
        }

        // Same focus wrapper as `Button`: a 2px border that is the focus ring.
        let mut button = div()
            .id(self.id)
            .flex_shrink_0()
            .rounded(px(8.0))
            .border_2()
            .border_color(rgba(0x00000000));

        if let (true, Some(on_click)) = (enabled, self.on_click) {
            let hover = theme.hover;
            let label = self.label.clone();
            let shortcut = self.shortcut.clone();
            button = button
                .tab_index(0)
                .focus(move |style| style.border_color(theme.focus_ring))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(move |event, window, cx| on_click(event, window, cx))
                .tooltip(move |_, cx| Tooltip::view(label.clone(), shortcut.clone(), cx));
            face = face.hover(move |style| style.bg(hover));
        }

        button.child(face)
    }
}

/// The small label shown while the pointer rests on a control.
pub struct Tooltip {
    label: SharedString,
    shortcut: Option<SharedString>,
}

impl Tooltip {
    pub fn view(label: SharedString, shortcut: Option<SharedString>, cx: &mut App) -> AnyView {
        cx.new(|_| Self { label, shortcut }).into()
    }
}

impl Render for Tooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::default();

        div()
            .flex()
            .items_center()
            .gap_2()
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(RADIUS_MD))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface)
            .text_size(px(12.0))
            .text_color(theme.text)
            .child(self.label.clone())
            .children(
                self.shortcut
                    .clone()
                    .filter(|shortcut| !shortcut.is_empty())
                    .map(|shortcut| div().text_color(theme.text_muted).child(shortcut)),
            )
    }
}
