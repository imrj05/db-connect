//! The fixed navigation column and the labelled groups inside it.

use gpui::{div, prelude::*, px, AnyElement, App, FontWeight, SharedString, Window};

use crate::theme::Theme;

/// The sidebar shell: a brand title followed by any number of sections.
#[derive(IntoElement)]
pub struct Sidebar {
    title: SharedString,
    sections: Vec<AnyElement>,
}

impl Sidebar {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            sections: Vec::new(),
        }
    }

    pub fn section(mut self, section: impl IntoElement) -> Self {
        self.sections.push(section.into_any_element());
        self
    }
}

impl RenderOnce for Sidebar {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let theme = Theme::default();

        div()
            .w(px(240.0))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .gap_6()
            .p_6()
            .bg(theme.sidebar)
            .text_color(theme.sidebar_text)
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.title),
            )
            .children(self.sections)
    }
}

/// A titled group of sidebar entries.
#[derive(IntoElement)]
pub struct SidebarSection {
    title: SharedString,
    children: Vec<AnyElement>,
}

impl SidebarSection {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            children: Vec::new(),
        }
    }

    pub fn child(mut self, child: impl IntoElement) -> Self {
        self.children.push(child.into_any_element());
        self
    }
}

impl RenderOnce for SidebarSection {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().text_sm().child(self.title))
            .children(self.children)
    }
}
