//! The Triggers panel under a table tab's Structure view: the table's triggers
//! on the left, the selected one's definition on the right.

use gpui::{
    div, prelude::*, px, Context, FontWeight, MouseButton, SharedString, StyledText, Task, Window,
};

use super::components::sql_highlights;
use super::tabs::TableRef;
use super::{Button, EmptyState};
use crate::db::{self, Connection, Trigger};
use crate::theme::Theme;

const MONO: &str = "Menlo";
const COLUMNS: [(&str, f32); 4] = [
    ("Name", 148.0),
    ("Event", 96.0),
    ("Timing", 84.0),
    ("Statement", 150.0),
];

pub(super) struct TriggersView {
    table: TableRef,
    connection: Connection,
    result: Option<Result<Vec<Trigger>, db::DbError>>,
    load: Option<Task<()>>,
    selected: Option<usize>,
}

impl TriggersView {
    pub(super) fn new(table: TableRef, connection: Connection, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            table,
            connection,
            result: None,
            load: None,
            selected: None,
        };
        view.reload(cx);
        view
    }

    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        if self.load.is_some() {
            return;
        }
        let connection = self.connection.clone();
        let table = self.table.clone();
        if matches!(self.result, Some(Err(_))) {
            self.result = None;
        }
        self.load = Some(cx.spawn(async move |this, cx| {
            let result =
                db::run(async move { connection.table_triggers(&table.schema, &table.name).await })
                    .await;
            let _ = this.update(cx, |view, cx| {
                view.result = Some(result);
                view.load = None;
                // The list shows a trigger's definition from the start, so the
                // panel is useful before the first click; a reload can also
                // leave fewer triggers than the one selected.
                view.selected = match &view.result {
                    Some(Ok(triggers)) if !triggers.is_empty() => view
                        .selected
                        .filter(|index| *index < triggers.len())
                        .or(Some(0)),
                    Some(Ok(_)) => None,
                    _ => view.selected,
                };
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn list(&self, triggers: &[Trigger], theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rows = div()
            .id("trigger-list")
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .overflow_y_scroll()
            .when(triggers.is_empty(), |list| {
                list.p_4()
                    .text_color(theme.text_muted)
                    .child("This table has no triggers")
            });
        rows.style().restrict_scroll_to_axis = Some(true);
        rows = rows.children(triggers.iter().enumerate().map(|(index, trigger)| {
            let selected = self.selected == Some(index);
            let timing = if trigger.enabled {
                trigger.timing.clone()
            } else {
                format!("{} (disabled)", trigger.timing)
            };
            div()
                .id(("trigger", index))
                .flex()
                .w_full()
                .border_b_1()
                .border_color(theme.border_subtle)
                .font_family(MONO)
                .text_size(px(12.0))
                .cursor_pointer()
                .when(selected, |row| row.bg(theme.selection_muted))
                .when(!selected, |row| {
                    row.hover(move |style| style.bg(theme.hover))
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |view, _, _, cx| {
                        view.selected = Some(index);
                        cx.notify();
                    }),
                )
                .children(
                    [
                        Some(trigger.name.as_str()),
                        Some(trigger.event.as_str()),
                        Some(timing.as_str()),
                        Some(trigger.statement.as_str()),
                    ]
                    .into_iter()
                    .enumerate()
                    .map(|(column, value)| {
                        div()
                            .w(px(COLUMNS[column].1))
                            .flex_shrink_0()
                            .when(column == COLUMNS.len() - 1, |cell| cell.flex_grow())
                            .when(column > 0, |cell| {
                                cell.border_l_1().border_color(theme.border_subtle)
                            })
                            .px(px(8.0))
                            .py(px(4.0))
                            .whitespace_normal()
                            .child(value.unwrap_or("").to_owned())
                    }),
                )
        }));

        div()
            .flex_1()
            .min_w(px(0.0))
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .border_b_1()
                    .border_color(theme.border_subtle)
                    .bg(theme.surface_muted)
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .children(COLUMNS.iter().enumerate().map(|(column, (label, width))| {
                        div()
                            .w(px(*width))
                            .flex_shrink_0()
                            .when(column == COLUMNS.len() - 1, |cell| cell.flex_grow())
                            .when(column > 0, |cell| {
                                cell.border_l_1().border_color(theme.border_subtle)
                            })
                            .px(px(8.0))
                            .py(px(4.0))
                            .child(*label)
                    })),
            )
            .child(rows)
    }

    /// The trigger in the list the panel is showing, if any.
    fn chosen<'a>(&self, triggers: &'a [Trigger]) -> Option<&'a Trigger> {
        self.selected.and_then(|index| triggers.get(index))
    }

    fn definition(&self, triggers: &[Trigger], theme: Theme) -> impl IntoElement {
        let definition = self
            .chosen(triggers)
            .map(|trigger| trigger.definition.clone());
        div()
            .w(px(300.0))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(theme.border)
            .child(match definition {
                None => div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child("No row selected")
                    .into_any_element(),
                Some(definition) => div()
                    .id("trigger-definition")
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .p_3()
                    .font_family(MONO)
                    .text_size(px(12.0))
                    .text_color(theme.text)
                    .child(
                        StyledText::new(SharedString::from(definition.clone()))
                            .with_highlights(sql_highlights(&definition)),
                    )
                    .into_any_element(),
            })
    }
}

impl Render for TriggersView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::default();
        let message = match &self.result {
            None => EmptyState::new("Reading triggers…"),
            Some(Err(error)) => {
                EmptyState::new("Couldn’t read the triggers").description(error.to_string())
            }
            Some(Ok(triggers)) => {
                return div()
                    .size_full()
                    .flex()
                    .child(self.list(triggers, theme, cx))
                    .child(self.definition(triggers, theme))
                    .into_any_element();
            }
        };
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .gap_2()
            .p_4()
            .child(message)
            .when(self.result.is_some(), |body| {
                body.child(
                    Button::new("retry-triggers", "Retry")
                        .on_click(cx.listener(|view, _, _, cx| view.reload(cx))),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trigger(name: &str, event: &str) -> Trigger {
        Trigger {
            name: name.into(),
            event: event.into(),
            timing: "BEFORE".into(),
            statement: "audit_row()".into(),
            definition: format!("create trigger {name} before {event} orders()"),
            enabled: true,
        }
    }

    fn view(selected: Option<usize>) -> TriggersView {
        TriggersView {
            table: TableRef::new("public", "orders"),
            connection: Connection::unconnected(),
            result: None,
            load: None,
            selected,
        }
    }

    #[test]
    fn the_selected_row_names_its_definition_and_a_stale_one_names_none() {
        let triggers = [trigger("a", "UPDATE"), trigger("b", "INSERT")];
        assert_eq!(view(Some(1)).chosen(&triggers).unwrap().name, "b");
        assert!(view(Some(7)).chosen(&triggers).is_none());
        assert!(view(None).chosen(&triggers).is_none());
    }
}
