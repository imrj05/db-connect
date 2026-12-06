//! The read-only column grid in a table tab's Structure view.

use gpui::{div, prelude::*, px, Context, Entity, Subscription, Task, Window};

use super::metadata_grid::{self, Cell, Column};
use super::tabs::TableRef;
use super::{Button, EmptyState, TextField};
use crate::db::{self, Connection, StructureColumn};
use crate::theme::Theme;

const COLUMNS: [Column; 7] = [
    Column {
        label: "Column",
        width: 126.0,
    },
    Column {
        label: "Type",
        width: 142.0,
    },
    Column {
        label: "Nullable",
        width: 68.0,
    },
    Column {
        label: "Check",
        width: 154.0,
    },
    Column {
        label: "Default",
        width: 148.0,
    },
    Column {
        label: "Foreign key",
        width: 144.0,
    },
    Column {
        label: "Comment",
        width: 148.0,
    },
];
const MONO: &str = "Menlo";

pub(super) struct StructureView {
    table: TableRef,
    connection: Connection,
    search: Entity<TextField>,
    result: Option<Result<Vec<StructureColumn>, db::DbError>>,
    load: Option<Task<()>>,
    _search_observer: Subscription,
}

impl StructureView {
    pub(super) fn new(table: TableRef, connection: Connection, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| TextField::new("Search columns", cx));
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
                db::run(
                    async move { connection.table_structure(&table.schema, &table.name).await },
                )
                .await;
            let _ = this.update(cx, |view, cx| {
                view.result = Some(result);
                view.load = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn grid(&self, columns: &[StructureColumn], query: &str, theme: Theme) -> impl IntoElement {
        let chip = |name: &str| {
            div()
                .px(px(7.0))
                .py(px(2.0))
                .rounded(px(4.0))
                .bg(theme.selection_muted)
                .text_color(theme.accent)
                .font_family(MONO)
                .whitespace_normal()
                .child(name.to_owned())
        };
        let keys = primary_key(columns);
        let empty = if columns.is_empty() {
            "No columns available"
        } else {
            "No matching columns"
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .px(px(8.0))
                    .py(px(4.0))
                    .border_b_1()
                    .border_color(theme.border)
                    .text_size(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .min_w(px(0.0))
                            .items_center()
                            .gap_2()
                            .text_color(theme.text_muted)
                            .when(keys.is_empty(), |keys| keys.child("No primary key"))
                            .when(!keys.is_empty(), |row| {
                                row.child("Primary key")
                                    .children(keys.into_iter().map(chip))
                            }),
                    )
                    .child(
                        div()
                            .w(px(192.0))
                            .flex_shrink_0()
                            .child(self.search.clone()),
                    ),
            )
            .child(metadata_grid::grid(
                "structure",
                &COLUMNS,
                rows(columns, query),
                empty,
                theme,
            ))
    }
}

impl Render for StructureView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let message = match &self.result {
            None => EmptyState::new("Loading columns…"),
            Some(Err(error)) => {
                EmptyState::new("Couldn’t load Structure").description(error.to_string())
            }
            Some(Ok(columns)) => {
                return self
                    .grid(columns, self.search.read(cx).text(), Theme::default())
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
                    Button::new("retry-structure", "Retry")
                        .on_click(cx.listener(|view, _, _, cx| view.reload(cx))),
                )
            })
            .into_any_element()
    }
}

fn primary_key(columns: &[StructureColumn]) -> Vec<&str> {
    let mut keys = columns
        .iter()
        .filter_map(|column| Some((column.key_position?, column.name.as_str())))
        .collect::<Vec<_>>();
    keys.sort_unstable_by_key(|&(position, _)| position);
    keys.into_iter().map(|(_, name)| name).collect()
}

fn matching_columns<'a>(
    columns: &'a [StructureColumn],
    query: &str,
) -> impl Iterator<Item = &'a StructureColumn> {
    let query = query.trim().to_lowercase();
    columns
        .iter()
        .filter(move |column| query.is_empty() || column.name.to_lowercase().contains(&query))
}

fn rows(columns: &[StructureColumn], query: &str) -> Vec<Vec<Cell>> {
    matching_columns(columns, query)
        .map(|column| {
            let checks = column.checks.join("; ");
            let keys = column.foreign_keys.join("; ");
            vec![
                Some(column.name.clone()),
                Some(column.type_name.clone()),
                Some(if column.nullable { "Yes" } else { "No" }.to_string()),
                (!checks.is_empty()).then_some(checks),
                column.default.clone(),
                (!keys.is_empty()).then_some(keys),
                column.comment.clone(),
            ]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(name: &str, key_position: Option<i32>) -> StructureColumn {
        StructureColumn {
            name: name.into(),
            type_name: "integer".into(),
            nullable: false,
            default: None,
            key_position,
            foreign_keys: Vec::new(),
            checks: Vec::new(),
            comment: None,
        }
    }

    #[test]
    fn search_matches_column_names_without_reordering_them() {
        let columns = [
            column("customer_id", None),
            column("total", None),
            column("OrderID", None),
        ];
        let names = matching_columns(&columns, " ID ")
            .map(|column| column.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, ["customer_id", "OrderID"]);
        assert_eq!(matching_columns(&columns, "missing").count(), 0);
        assert_eq!(matching_columns(&columns, " ").count(), 3);
    }

    #[test]
    fn key_chips_use_declared_key_order_not_column_order() {
        let columns = [
            column("id", Some(2)),
            column("total", None),
            column("tenant_id", Some(1)),
        ];
        assert_eq!(primary_key(&columns), ["tenant_id", "id"]);
    }

    #[test]
    fn a_row_names_every_definition_and_dashes_the_empty_ones() {
        let mut order = column("customer_id", None);
        order.foreign_keys = vec!["public.customers.id".into()];
        order.comment = Some("Who placed it".into());
        let rows = rows(&[order], "");
        assert_eq!(rows[0][3], None, "no check");
        assert_eq!(rows[0][5].as_deref(), Some("public.customers.id"));
        assert_eq!(rows[0][6].as_deref(), Some("Who placed it"));
    }
}
