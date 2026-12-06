//! The read-only index grid in a table tab's Index view.

use gpui::{div, prelude::*, px, Context, Entity, Subscription, Task, Window};

use super::metadata_grid::{self, Cell, Column};
use super::tabs::TableRef;
use super::{Button, EmptyState, TextField};
use crate::db::{self, Connection, TableIndex};
use crate::theme::Theme;

const COLUMNS: [Column; 8] = [
    Column {
        label: "Index",
        width: 156.0,
    },
    Column {
        label: "Algorithm",
        width: 96.0,
    },
    Column {
        label: "Unique",
        width: 64.0,
    },
    Column {
        label: "Column",
        width: 132.0,
    },
    Column {
        label: "Condition",
        width: 140.0,
    },
    Column {
        label: "Include",
        width: 120.0,
    },
    Column {
        label: "Storage",
        width: 130.0,
    },
    Column {
        label: "Comment",
        width: 120.0,
    },
];

pub(super) struct IndexView {
    table: TableRef,
    connection: Connection,
    search: Entity<TextField>,
    result: Option<Result<Vec<TableIndex>, db::DbError>>,
    load: Option<Task<()>>,
    _search_observer: Subscription,
}

impl IndexView {
    pub(super) fn new(table: TableRef, connection: Connection, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextField::new("Search index", cx));
        let mut view = Self {
            table,
            connection,
            _search_observer: cx.observe(&search, |_, _, cx| cx.notify()),
            search,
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
                db::run(async move { connection.table_indexes(&table.schema, &table.name).await })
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

impl Render for IndexView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let message = match &self.result {
            None => EmptyState::new("Loading indexes…"),
            Some(Err(error)) => {
                EmptyState::new("Couldn’t load Index").description(error.to_string())
            }
            Some(Ok(indexes)) => {
                let rows = rows(indexes, self.search.read(cx).text());
                let empty = if indexes.is_empty() {
                    "This table has no indexes"
                } else {
                    "No matching indexes"
                };
                return div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_end()
                            .px(px(8.0))
                            .py(px(4.0))
                            .border_b_1()
                            .border_color(Theme::default().border)
                            .child(
                                div()
                                    .w(px(192.0))
                                    .flex_shrink_0()
                                    .child(self.search.clone()),
                            ),
                    )
                    .child(metadata_grid::grid(
                        "index",
                        &COLUMNS,
                        rows,
                        empty,
                        Theme::default(),
                    ))
                    .into_any_element();
            }
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .p_4()
            .child(message)
            .when(self.result.is_some(), |body| {
                body.child(
                    Button::new("retry-index", "Retry")
                        .on_click(cx.listener(|view, _, _, cx| view.reload(cx))),
                )
            })
            .into_any_element()
    }
}

/// One line per index column, as the reference lists them; the index's own
/// properties sit on its first line. Indexes whose name doesn't match `query`
/// are left out.
fn rows(indexes: &[TableIndex], query: &str) -> Vec<Vec<Cell>> {
    let query = query.trim().to_lowercase();
    let mut rows = Vec::new();
    for index in indexes {
        if !query.is_empty() && !index.name.to_lowercase().contains(&query) {
            continue;
        }
        let extras = [
            index.condition.clone(),
            (!index.include.is_empty()).then(|| index.include.join(", ")),
            index.storage_parameters.clone(),
            index.comment.clone(),
        ];
        let mut columns: Vec<&str> = index.columns.iter().map(String::as_str).collect();
        if columns.is_empty() {
            columns.push("");
        }
        for (position, column) in columns.into_iter().enumerate() {
            let mut row = vec![
                Some(index.name.clone()),
                Some(index.algorithm.clone()),
                Some(if index.unique { "TRUE" } else { "FALSE" }.to_string()),
                (!column.is_empty()).then(|| column.to_string()),
            ];
            if position == 0 {
                row.extend(extras.iter().cloned());
            } else {
                row.extend([None, None, None, None]);
            }
            rows.push(row);
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(name: &str, columns: &[&str]) -> TableIndex {
        TableIndex {
            name: name.into(),
            algorithm: "btree".into(),
            unique: name.ends_with("pkey"),
            columns: columns.iter().map(|column| column.to_string()).collect(),
            condition: None,
            include: Vec::new(),
            storage_parameters: None,
            comment: None,
        }
    }

    #[test]
    fn a_composite_index_lists_its_columns_on_separate_lines() {
        let rows = rows(
            &[
                index("orders_pkey", &["id"]),
                index("orders_tenant_idx", &["a", "b"]),
            ],
            "",
        );
        let shown: Vec<_> = rows
            .iter()
            .map(|row| (row[0].clone(), row[2].clone(), row[3].clone()))
            .collect();
        assert_eq!(
            shown,
            [
                (
                    Some("orders_pkey".into()),
                    Some("TRUE".into()),
                    Some("id".into())
                ),
                (
                    Some("orders_tenant_idx".into()),
                    Some("FALSE".into()),
                    Some("a".into())
                ),
                (
                    Some("orders_tenant_idx".into()),
                    Some("FALSE".into()),
                    Some("b".into())
                ),
            ]
        );
    }

    #[test]
    fn a_partial_index_shows_its_condition_once() {
        let mut partial = index("orders_recent_idx", &["placed_at", "id"]);
        partial.condition = Some("(placed_at > now())".into());
        partial.include = vec!["total".into()];
        partial.storage_parameters = Some("fillfactor=70".into());
        let rows = rows(&[partial], "");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0][4].as_deref(), Some("(placed_at > now())"));
        assert_eq!(rows[0][5].as_deref(), Some("total"));
        assert_eq!(rows[0][6].as_deref(), Some("fillfactor=70"));
        assert_eq!(rows[1][4..], [None, None, None, None]);
    }

    #[test]
    fn search_matches_index_names() {
        let indexes = [
            index("orders_pkey", &["id"]),
            index("orders_customer_idx", &["c"]),
        ];
        let names = |query| {
            rows(&indexes, query)
                .into_iter()
                .filter_map(|row| row[0].clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(" CUSTOMER "), ["orders_customer_idx"]);
        assert_eq!(names("pkey"), ["orders_pkey"]);
        assert_eq!(names("missing"), Vec::<String>::new());
        assert_eq!(names(" ").len(), 2);
    }
}
