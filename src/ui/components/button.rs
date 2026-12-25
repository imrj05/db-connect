//! A clickable action control.
//!
//! An enabled button is a tab stop: Tab reaches it, and Enter or Space clicks it
//! (GPUI clicks a focused element on either key). A mouse click does not focus
//! it, so the focus ring shows only when you got there from the keyboard, and a
//! field you were typing in keeps its focus.

use std::rc::Rc;

use gpui::{
    div, prelude::*, px, rgba, svg, App, ClickEvent, ElementId, FocusHandle, FontWeight,
    MouseButton, SharedString, Window,
};

use crate::icons::{IconKind, IconTone};
use crate::theme::{Theme, RADIUS_MD};

/// The hover group shared by a button's focus wrapper and its face.
const GROUP: &str = "button";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonVariant {
    /// The main action of the surface it sits on.
    Primary,
    /// A supporting action.
    Secondary,
    /// An action that changes data, such as running a write on staging.
    Danger,
}

/// Which side of a split button this half is: its inner edge is square, and
/// the two halves touch.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Join {
    /// The button's own corners, all round.
    None,
    /// The left half: square on the right.
    Left,
    /// The right half: square on the left.
    Right,
}

#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    variant: ButtonVariant,
    disabled: bool,
    /// A handle the owner moves focus with, as a modal does to keep Tab inside it.
    focus: Option<FocusHandle>,
    join: Join,
    /// Drawn after the label, such as a split button's chevron.
    icon: Option<IconKind>,
    /// A shortcut or note after the label, faded like a keycap: coss's button
    /// with a keyboard hint.
    hint: Option<SharedString>,
    on_click: Option<Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>>,
}

impl Button {
    /// `id` must be unique among the elements of the containing view. It also
    /// keeps the button's focus across renders, so two buttons that replace each
    /// other in place (Connect, Disconnect) should share one id.
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            variant: ButtonVariant::Secondary,
            disabled: false,
            focus: None,
            join: Join::None,
            icon: None,
            hint: None,
            on_click: None,
        }
    }

    /// One half of a split button.
    pub fn join(mut self, join: Join) -> Self {
        self.join = join;
        self
    }

    /// An icon after the label; with an empty label, the icon alone.
    pub fn icon(mut self, icon: IconKind) -> Self {
        self.icon = Some(icon);
        self
    }

    /// A muted note after the label, such as the shortcut that runs it.
    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub fn primary(mut self) -> Self {
        self.variant = ButtonVariant::Primary;
        self
    }

    pub fn danger(mut self) -> Self {
        self.variant = ButtonVariant::Danger;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Focuses through `focus` instead of a handle of the button's own.
    pub fn track_focus(mut self, focus: &FocusHandle) -> Self {
        self.focus = Some(focus.clone());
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
                (ButtonVariant::Danger, false) => (
                    theme.danger_solid,
                    theme.danger_solid,
                    theme.danger_solid_text,
                    theme.danger_solid,
                ),
                (ButtonVariant::Secondary, false) => {
                    (theme.surface, theme.hover, theme.text, theme.border_input)
                }
            };

        let tone = match (self.variant, self.disabled) {
            (_, true) => IconTone::Subtle,
            (ButtonVariant::Secondary, false) => IconTone::Primary,
            _ => IconTone::OnAccent,
        };
        let icon_only = self.label.is_empty();
        let face = div()
            // design.md §6: the `md` control height.
            .h(px(28.0))
            .px(px(if icon_only { 6.0 } else { 12.0 }))
            .flex()
            .items_center()
            .justify_center()
            .gap_1();
        let mut face = match self.join {
            Join::None => face.rounded(px(RADIUS_MD)),
            Join::Left => face.rounded_l(px(RADIUS_MD)),
            Join::Right => face.rounded_r(px(RADIUS_MD)),
        };
        face = face
            .relative()
            .overflow_hidden()
            .border_1()
            .border_color(border_color)
            .bg(background)
            .text_color(text_color)
            // design.md §5: control text is 12 / 500.
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .when(!icon_only, |face| face.child(self.label))
            .children(self.hint.map(|hint| {
                // The label's own colour, faded, so it works on a fill as well
                // as on a surface.
                let mut hint_color = text_color;
                hint_color.a *= 0.68;
                div().text_color(hint_color).child(hint)
            }))
            .children(self.icon.map(|icon| {
                svg()
                    .path(icon.path(tone))
                    .size(px(12.0))
                    .text_color(text_color)
            }));

        if self.join == Join::Right {
            // A short line in the label's colour marks the seam.
            let mut seam = text_color;
            seam.a = 0.4;
            face = face.relative().border_l_0().child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(6.0))
                    .bottom(px(6.0))
                    .w(px(1.0))
                    .bg(seam),
            );
        }
        // A filled button carries the 1px top highlight coss puts inside its
        // primary and destructive fills.
        if !self.disabled && self.variant != ButtonVariant::Secondary && self.join == Join::None {
            face = face.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(1.0))
                    .bg(rgba(0xffffff29)),
            );
        }
        if !self.disabled {
            face = face.group_hover(GROUP, move |style| style.bg(background_hover));
        }

        // The focusable element is a wrapper whose 2px border is the focus ring,
        // drawn outside the face exactly like `TextField`'s, so focusing never
        // shifts the layout and the two controls line up.
        let mut button = div()
            .id(self.id)
            .group(GROUP)
            .flex()
            .flex_col()
            .rounded(px(RADIUS_MD + 2.0))
            .border_2()
            .border_color(rgba(0x00000000))
            // Each half's focus ring is outside its face: pull the right half
            // back over both rings so the faces touch.
            .when(self.join == Join::Right, |button| button.ml(px(-4.0)));

        if let (false, Some(on_click)) = (self.disabled, self.on_click) {
            if let Some(focus) = &self.focus {
                button = button.track_focus(focus);
            }
            button = button
                // A disabled button is skipped by Tab.
                .tab_index(0)
                .focus(move |style| style.border_color(theme.focus_ring))
                // Runs before GPUI's own focus-on-click listener and stops it.
                // The click itself still happens.
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(move |event, window, cx| on_click(event, window, cx));
        }

        button.child(face)
    }
}
