//! A checkbox with a label, and a third state for "some of these" (design.md
//! §9's export tree: a schema with some of its tables ticked).
//!
//! Like [`super::Button`], it is a tab stop that Enter or Space toggles, and a
//! mouse click doesn't move focus to it.

use std::rc::Rc;

use gpui::{
    div, prelude::*, px, rgba, svg, App, ClickEvent, ElementId, MouseButton, SharedString, Window,
};

use crate::icons::{IconKind, IconTone};
use crate::theme::{Theme, RADIUS_SM};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckState {
    Unchecked,
    /// Some, not all, of what it stands for.
    Mixed,
    Checked,
}

impl CheckState {
    pub fn from_count(checked: usize, total: usize) -> Self {
        match checked {
            0 => Self::Unchecked,
            count if count >= total => Self::Checked,
            _ => Self::Mixed,
        }
    }
}

impl From<bool> for CheckState {
    fn from(checked: bool) -> Self {
        if checked {
            Self::Checked
        } else {
            Self::Unchecked
        }
    }
}

type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Checkbox {
    id: ElementId,
    state: CheckState,
    label: SharedString,
    mono: bool,
    disabled: bool,
    on_click: Option<ClickHandler>,
}

impl Checkbox {
    pub fn new(
        id: impl Into<ElementId>,
        state: impl Into<CheckState>,
        label: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            state: state.into(),
            label: label.into(),
            mono: false,
            disabled: false,
            on_click: None,
        }
    }

    /// Shown but not clickable, such as a column that must stay.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// The label in the data font, for table and schema names.
    pub fn mono(mut self) -> Self {
        self.mono = true;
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

impl RenderOnce for Checkbox {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let theme = Theme::default();
        let filled = self.state != CheckState::Unchecked && !self.disabled;
        let mark = match self.state {
            CheckState::Checked => Some(IconKind::Check),
            CheckState::Mixed => Some(IconKind::Minus),
            CheckState::Unchecked => None,
        };
        let tone = if self.disabled {
            IconTone::Subtle
        } else {
            IconTone::OnAccent
        };

        let mut row = div()
            .id(self.id)
            .rounded(px(RADIUS_SM))
            .border_2()
            .border_color(rgba(0x00000000))
            .flex()
            .items_center()
            .gap_2()
            .min_w(px(0.0))
            .child(
                div()
                    .size(px(16.0))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(RADIUS_SM))
                    .border_1()
                    .border_color(if filled {
                        theme.accent
                    } else {
                        theme.border_input
                    })
                    .bg(if filled {
                        theme.accent
                    } else if self.disabled {
                        theme.disabled
                    } else {
                        theme.surface
                    })
                    // GPUI paints an SVG in its text colour; with none it draws nothing.
                    .children(mark.map(|icon| {
                        svg()
                            .path(icon.path(tone))
                            .size(px(12.0))
                            .text_color(if self.disabled {
                                theme.disabled_text
                            } else {
                                theme.accent_text
                            })
                    })),
            )
            .child(
                div()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(if self.mono { 12.0 } else { 13.0 }))
                    .when(self.mono, |label| label.font_family("Menlo"))
                    .text_color(if self.disabled {
                        theme.disabled_text
                    } else {
                        theme.text
                    })
                    .child(self.label),
            );

        if let (false, Some(on_click)) = (self.disabled, self.on_click) {
            row = row
                .tab_index(0)
                .cursor_pointer()
                .focus(move |style| style.border_color(theme.focus_ring))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(move |event, window, cx| on_click(event, window, cx));
        }
        row
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_partial_count_is_mixed() {
        assert_eq!(CheckState::from_count(0, 3), CheckState::Unchecked);
        assert_eq!(CheckState::from_count(2, 3), CheckState::Mixed);
        assert_eq!(CheckState::from_count(3, 3), CheckState::Checked);
        assert_eq!(CheckState::from_count(0, 0), CheckState::Unchecked);
    }
}
