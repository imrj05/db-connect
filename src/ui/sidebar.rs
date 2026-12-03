//! The fixed navigation column and the labelled groups inside it.

use gpui::{div, prelude::*, px, svg, AnyElement, App, FontWeight, SharedString, Window};

use crate::theme::Theme;

/// The sidebar shell: a brand title followed by any number of sections.
#[derive(IntoElement)]
pub struct Sidebar {
    title: SharedString,
    icon: Option<SharedString>,
    sections: Vec<AnyElement>,
}

impl Sidebar {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            icon: None,
            sections: Vec::new(),
        }
    }

    /// A leading icon for the brand, given as an asset path.
    pub fn icon(mut self, icon: impl Into<SharedString>) -> Self {
        self.icon = Some(icon.into());
        self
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
            .gap_4()
            .p_3()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.border)
            .text_color(theme.sidebar_text)
            .child({
                let mut header = div().flex().items_center().gap_2();

                if let Some(icon) = self.icon {
                    header = header.child(
                        svg()
                            .path(icon)
                            .w(px(20.0))
                            .h(px(20.0))
                            .text_color(Theme::default().sidebar_text),
                    );
                }

                header.px(px(8.0)).pt(px(4.0)).child(
                    div()
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(self.title),
                )
            })
            .child(
                // Sections scroll under a fixed brand header; `min_h(0)` lets the
                // column shrink below its content so the overflow can scroll.
                div()
                    .id("sidebar-sections")
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .children(self.sections),
            )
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
        let theme = Theme::default();

        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                // design.md §5: section labels are 11 / 600, uppercase. GPUI 0.2.2
                // has no letter-spacing, so the 0.06em tracking is not applied.
                div()
                    .px(px(8.0))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.sidebar_text_muted)
                    .child(self.title.to_uppercase()),
            )
            .children(self.children)
    }
}
