//! A development-only screen that shows every component in the kit.
//!
//! Run with `DB_CONNECT_GALLERY=1 cargo run` to inspect the components.

use gpui::{div, prelude::*, px, svg, Context, Entity, Window};

use super::{Button, EmptyState, ListRow, Panel, TextField};
use crate::icons::{IconKind, IconTone};
use crate::theme::Theme;

pub struct Gallery {
    host: Entity<TextField>,
}

impl Gallery {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let host = cx.new(|cx| TextField::new("localhost", cx));
        // Re-render the gallery when the field's text changes.
        cx.observe(&host, |_, _, cx| cx.notify()).detach();
        Self { host }
    }
}

impl Render for Gallery {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::default();
        let host = self.host.clone();
        let host_text = self.host.read(cx).text().to_string();

        div()
            .size_full()
            .p_8()
            .flex()
            .flex_col()
            .gap_4()
            .bg(theme.canvas)
            .text_color(theme.text)
            .child(
                Panel::new("Buttons").child(
                    div()
                        .flex()
                        .gap_2()
                        .child(
                            Button::new("connect", "Connect")
                                .primary()
                                .on_click(|_, _, _| {}),
                        )
                        .child(Button::new("cancel", "Cancel"))
                        .child(
                            Button::new("unavailable", "Unavailable")
                                .primary()
                                .disabled(true),
                        ),
                ),
            )
            .child(
                Panel::new("List rows").child(
                    div()
                        .flex()
                        .flex_col()
                        .child(
                            ListRow::new("analytics", "analytics")
                                .detail("PostgreSQL 16")
                                .selected(true)
                                .on_click(|_, _, _| {}),
                        )
                        .child(ListRow::new("billing", "billing").detail("PostgreSQL 15")),
                ),
            )
            .child(
                Panel::new("Empty state").child(
                    EmptyState::new("No results")
                        .description("Run a query to see its output.")
                        .hint("Results appear here."),
                ),
            )
            .child(
                Panel::new("Icons")
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_4()
                            .child(icon(IconKind::CircleStack))
                            .child(icon(IconKind::TableCells))
                            .child(icon(IconKind::ChevronRight))
                            .child(icon(IconKind::ChevronDown)),
                    )
                    .child(
                        ListRow::new("icon-row", "widgets")
                            .icon(IconKind::TableCells.path(IconTone::Primary))
                            .detail("A list row with a leading icon"),
                    ),
            )
            .child(
                Panel::new("Text field").child(host.clone()).child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .text_color(theme.text_muted)
                                .child(format!("Value: \"{host_text}\"")),
                        )
                        .child(
                            Button::new("reset", "Reset")
                                .on_click(move |_, _, cx| {
                                    host.update(cx, |field, cx| field.set_text("", cx))
                                })
                                .disabled(host_text.is_empty()),
                        ),
                ),
            )
    }
}

fn icon(kind: IconKind) -> impl IntoElement {
    svg()
        .path(kind.path(IconTone::Primary))
        .w(px(24.0))
        .h(px(24.0))
        .text_color(Theme::default().text)
}
