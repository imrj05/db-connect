//! The application view: the sidebar and the main content area.

use gpui::{div, prelude::*, Context, Entity, Window};

use super::{ConnectionForm, EmptyState, Gallery, Sidebar, SidebarSection};
use crate::theme::Theme;

pub struct Workspace {
    gallery: Option<Entity<Gallery>>,
    connections: Entity<ConnectionForm>,
}

impl Workspace {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            gallery: std::env::var_os("DB_CONNECT_GALLERY")
                .is_some()
                .then(|| cx.new(|cx| Gallery::new(cx))),
            connections: cx.new(|cx| ConnectionForm::new(cx)),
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
                        EmptyState::new("No saved connections")
                            .description("Profiles are not saved yet.")
                            .on_sidebar(),
                    ),
                ),
            )
            .child(div().flex_1().h_full().child(self.connections.clone()))
    }
}
