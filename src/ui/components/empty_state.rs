//! A placeholder shown where content would normally be.

use gpui::{div, prelude::*, App, FontWeight, SharedString, Window};

use crate::theme::Theme;

/// Which surface the empty state sits on; picks the matching palette and scale.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EmptyStateTone {
    /// The main canvas: larger title, canvas colors.
    Canvas,
    /// The sidebar: compact title, sidebar colors.
    Sidebar,
}

#[derive(IntoElement)]
pub struct EmptyState {
    title: SharedString,
    description: Option<SharedString>,
    hint: Option<SharedString>,
    tone: EmptyStateTone,
}

impl EmptyState {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            description: None,
            hint: None,
            tone: EmptyStateTone::Canvas,
        }
    }

    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub fn on_sidebar(mut self) -> Self {
        self.tone = EmptyStateTone::Sidebar;
        self
    }
}

impl RenderOnce for EmptyState {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let theme = Theme::default();

        let (title_color, description_color, hint_color) = match self.tone {
            EmptyStateTone::Canvas => (theme.text, theme.text_muted, theme.text_subtle),
            EmptyStateTone::Sidebar => (
                theme.sidebar_text,
                theme.sidebar_text_muted,
                theme.sidebar_text_muted,
            ),
        };

        let mut title = div().text_color(title_color).child(self.title);
        title = match self.tone {
            EmptyStateTone::Canvas => title.text_2xl().font_weight(FontWeight::SEMIBOLD),
            EmptyStateTone::Sidebar => title.text_sm(),
        };

        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(title)
            .children(
                self.description
                    .map(|description| div().text_color(description_color).child(description)),
            )
            .children(
                self.hint
                    .map(|hint| div().text_sm().text_color(hint_color).child(hint)),
            )
    }
}
