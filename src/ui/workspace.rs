//! The application view: the sidebar and the main content area.

use gpui::{div, prelude::*, Context, Entity, Window};

use super::{ConnectionForm, Explorer, FocusNext, FocusPrevious, Gallery, Sidebar, SidebarSection};
use crate::icons::{IconKind, IconTone};
use crate::theme::Theme;

pub struct Workspace {
    gallery: Option<Entity<Gallery>>,
    connections: Entity<ConnectionForm>,
    explorer: Entity<Explorer>,
}

impl Workspace {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let connections = cx.new(|cx| ConnectionForm::new(cx));

        #[cfg(debug_assertions)]
        let _ = connections.update(cx, |form, cx| form.autoconnect_from_env(cx));

        let explorer = cx.new(|cx| Explorer::new(connections.clone(), cx));
        // Pick up a connection that already exists, before any notification.
        let _ = explorer.update(cx, |explorer, cx| explorer.refresh(cx));

        Self {
            gallery: std::env::var_os("DB_CONNECT_GALLERY")
                .is_some()
                .then(|| cx.new(|cx| Gallery::new(cx))),
            connections,
            explorer,
        }
    }
}

impl Render for Workspace {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        // Tab moves focus even when nothing is focused yet.
        let root = div()
            .size_full()
            .on_action(|_: &FocusNext, window, _| window.focus_next())
            .on_action(|_: &FocusPrevious, window, _| window.focus_prev());

        if let Some(gallery) = self.gallery.clone() {
            return root.child(gallery);
        }

        let theme = Theme::default();

        root.flex()
            .bg(theme.canvas)
            .text_color(theme.text)
            .child(
                Sidebar::new("DB Connect")
                    .icon(IconKind::CircleStack.path(IconTone::Primary))
                    .section(SidebarSection::new("Explorer").child(self.explorer.clone())),
            )
            .child(div().flex_1().h_full().child(self.connections.clone()))
    }
}
