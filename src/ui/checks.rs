//! The Checks panel under a table tab's Index view.

use gpui::{div, prelude::*, Context, Task, Window};

use super::metadata_grid::{self, Cell, Column};
use super::tabs::TableRef;
use super::{Button, EmptyState};
use crate::db::{self, Check, Connection};
use crate::theme::Theme;

const COLUMNS: [Column; 3] = [
    Column {
        label: "Check",
        width: 180.0,
    },
    Column {
        label: "Column",
        width: 140.0,
    },
    Column {
        label: "Definition",
        width: 320.0,
    },
];

pub(super) struct ChecksView {
    table: TableRef,
    connection: Connection,
    result: Option<Result<Vec<Check>, db::DbError>>,
    load: Option<Task<()>>,
}

impl ChecksView {
    pub(super) fn new(table: TableRef, connection: Connection, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            table,
            connection,
            result: None,
            load: None,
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
                db::run(async move { connection.table_checks(&table.schema, &table.name).await })
                    .await;
            let _ = this.update(cx, |view, cx| {
                view.result = Some(result);
                view.load = None;
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Render for ChecksView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let message = match &self.result {
            None => EmptyState::new("Reading check constraints…"),
            Some(Err(error)) => {
                EmptyState::new("Couldn’t read the checks").description(error.to_string())
            }
            Some(Ok(checks)) => {
                let empty = if checks.is_empty() {
                    "This table has no check constraints"
                } else {
                    "No checks"
                };
                return metadata_grid::grid(
                    "checks",
                    &COLUMNS,
                    rows(checks),
                    empty,
                    Theme::default(),
                )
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
                    Button::new("retry-checks", "Retry")
                        .on_click(cx.listener(|view, _, _, cx| view.reload(cx))),
                )
            })
            .into_any_element()
    }
}

fn rows(checks: &[Check]) -> Vec<Vec<Cell>> {
    checks
        .iter()
        .map(|check| {
            vec![
                Some(check.name.clone()),
                (!check.columns.is_empty()).then(|| check.columns.join(", ")),
                Some(check.definition.clone()),
            ]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_check_names_its_columns_and_its_definition() {
        let rows = rows(&[
            Check {
                name: "products_price_check".into(),
                columns: vec!["price".into()],
                definition: "CHECK ((price >= (0)::numeric))".into(),
            },
            Check {
                name: "whole_row".into(),
                columns: Vec::new(),
                definition: "CHECK ((id > 0))".into(),
            },
        ]);
        assert_eq!(rows[0][0].as_deref(), Some("products_price_check"));
        assert_eq!(rows[0][1].as_deref(), Some("price"));
        assert_eq!(
            rows[0][2].as_deref(),
            Some("CHECK ((price >= (0)::numeric))")
        );
        assert_eq!(rows[1][1], None, "a whole-row check has no column");
    }
}
