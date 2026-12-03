//! The application view: the sidebar and the main content area.

use gpui::{div, prelude::*, Context, Entity, Window};

use super::{EmptyState, Gallery, Sidebar, SidebarSection};
use crate::theme::Theme;

pub struct Workspace {
    gallery: Option<Entity<Gallery>>,
}

impl Workspace {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            gallery: std::env::var_os("DB_CONNECT_GALLERY")
                .is_some()
                .then(|| cx.new(|cx| Gallery::new(cx))),
        }
    }
}

impl Render for Workspace {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(gallery) = self.gallery.clone() {
            return div().size_full().child(gallery);
        }

        let theme = Theme::default();

        div()
            .size_full()
            .flex()
            .bg(theme.canvas)
            .text_color(theme.text)
            .child(
                Sidebar::new("DB Connect").section(
                    SidebarSection::new("CONNECTIONS").child(
                        EmptyState::new("No connections yet")
                            .description("Connections are not available yet.")
                            .on_sidebar(),
                    ),
                ),
            )
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .items_center()
                    .gap_3()
                    .p_8()
                    .child(
                        EmptyState::new("Workspace")
                            .description("Database tools will appear here in a future release.")
                            .hint("This is a placeholder; no database features are implemented."),
                    ),
            )
    }
}
